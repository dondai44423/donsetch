//! Orientation canonicalization: one pipeline for every orientation.
//!
//! Align glyphs, table rules and pixels before line assembly. Rotated
//! text carries an angle. Upright vertical CJK needs the direction of
//! the text stream as well.

#![allow(dead_code)]
use super::engine::PageChars;

/// Return the frame rotation in counter-clockwise degrees, if any.
pub fn canonicalize(pc: &mut PageChars, rules: &mut [[f32; 4]]) -> Option<f32> {
    if pc.chars.is_empty() {
        return None;
    }

    // Mass-weighted angle histogram. STRICT bucketing: only angles within
    // 15° of a quarter count : floating noise in near-horizontal matrices
    // must never pick a quarter (round() at the 45° boundary breaks this
    // without the distance check).
    let mut mass = [0f32; 4]; // ccw quarters: 0,90,180,270
    let mut glyphs = 0;
    let mut down = 0;
    let mut prev: Option<&super::engine::PdfChar> = None;
    for c in &pc.chars {
        if c.cp.is_whitespace() {
            continue;
        }
        glyphs += 1;
        if c.angle.abs() < 15.0
            && super::layout::is_han_kana(c.cp)
            && !matches!(c.cp, '\u{ff00}'..='\u{ff65}')
        {
            if let Some(p) = prev {
                let size = c.size.max(p.size);
                let dx = (c.x0 + c.x1 - p.x0 - p.x1).abs() * 0.5;
                let dy = (c.y0 + c.y1 - p.y0 - p.y1) * 0.5;
                if dx < 0.4 * size && (0.4 * size..=1.3 * size).contains(&dy) {
                    down += 1;
                }
            }
            prev = Some(c);
        } else {
            prev = None;
        }
        let a = c.angle.rem_euclid(360.0);
        let q = ((a / 90.0).round() as i32).rem_euclid(4);
        let center = q as f32 * 90.0;
        let dist = (a - center).abs().min(360.0 - (a - center).abs());
        if dist > 15.0 {
            continue;
        }
        mass[q as usize] += c.size.max(1.0);
    }
    if crate::config::cfg().debug.pdf_matrix {
        for (i, c) in pc.chars.iter().take(6).enumerate() {
            crate::diag!(
                "[rot_dbg] i={i} cp={:?} angle={:.2} size={:.2} rt={}",
                c.cp,
                c.angle,
                c.size,
                c.rt
            );
        }
    }
    let total: f32 = mass.iter().sum();
    if total <= 0.0 {
        return None;
    }
    if crate::config::cfg().debug.pdf {
        crate::diag!(
            "[rotate] page {} mass: 0deg={:.0} 90deg={:.0} 180deg={:.0} 270deg={:.0} chars={} total={:.0}",
            pc.index,
            mass[0],
            mass[1],
            mass[2],
            mass[3],
            pc.chars.len(),
            total
        );
    }
    let (winner, wmass) = mass
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(i, m)| (i, *m))
        .unwrap();
    // Vertical-rl sets upright glyphs from top to bottom, right column
    // first. Require sustained adjacent steps across most of the page,
    // so a short label or a side note cannot rotate horizontal prose.
    if winner == 0 && down >= 8 && down * 3 >= glyphs * 2 {
        rotate_frame(pc, rules, 1.0);
        return Some(90.0);
    }
    if winner == 0 || wmass / total < 0.6 {
        // Already canonical, or mixed (rotated sidebar in landscape doc) :
        // leave it; mixed cases stay honest via the vertical note.
        return None;
    }

    // Rotate the frame so the dominant run becomes upright.
    // Glyph quarter-turn winner is counter-clockwise; to canonicalize we
    // rotate CLOCKWISE by winner*90°.
    // PDF matrices use y-up coordinates; glyph boxes use y-down. A
    // positive PDF text angle therefore needs the inverse screen turn.
    let ccw = ((4 - winner) % 4) as f32;
    rotate_frame(pc, rules, ccw);
    Some(ccw * 90.0)
}

/// Rotate all chars counter-clockwise around the frame by `quarters`*90°.
/// Coordinates are y-down screen space. For a CCW quarter turn:
///   (x, y) -> (y, W - x)     [90°]
///   (x, y) -> (W - x, H - y) [180°]
///   (x, y) -> (H - y, x)     [270°]
/// where W,H are the ORIGINAL page width/height. The page dims themselves
/// swap for odd turns.
fn rotate_frame(pc: &mut PageChars, rules: &mut [[f32; 4]], quarters: f32) {
    let q = quarters as i32 % 4;
    if q == 0 {
        return;
    }
    let (w, h) = (pc.width, pc.height);
    let turn = |[x0, y0, x1, y1]: [f32; 4]| match q {
        1 => [y0, w - x1, y1, w - x0],
        2 => [w - x1, h - y1, w - x0, h - y0],
        3 => [h - y1, x0, h - y0, x1],
        _ => [x0, y0, x1, y1],
    };
    for rule in rules {
        *rule = turn(*rule);
    }
    for c in pc.chars.iter_mut() {
        [c.x0, c.y0, c.x1, c.y1] = turn([c.x0, c.y0, c.x1, c.y1]);
        c.spacing_box = c.spacing_box.map(turn);
        c.angle = 0.0; // canonical now; assemble() filters angled chars
        c.rt = true;
    }
    if q == 1 || q == 3 {
        std::mem::swap(&mut pc.width, &mut pc.height);
    }
}

/// Rotate a BGRA page bitmap 90° CCW `quarters` times (paired with
/// rotate_frame so pixels and glyphs stay in the same frame).
pub fn rotate_bitmap_quarters(
    w: usize,
    h: usize,
    buf: &[u8],
    quarters: i32,
) -> (usize, usize, Vec<u8>) {
    let q = quarters.rem_euclid(4);
    match q {
        0 => (w, h, buf.to_vec()),
        2 => {
            let mut out = vec![0u8; buf.len()];
            for y in 0..h {
                for x in 0..w {
                    let src = (y * w + x) * 4;
                    let dst = ((h - 1 - y) * w + (w - 1 - x)) * 4;
                    out[dst..dst + 4].copy_from_slice(&buf[src..src + 4]);
                }
            }
            (w, h, out)
        }
        q => {
            // q=1 (CCW, matches rotate_frame q=1): (x,y) -> (y, W-1-x).
            // q=3 (CW): the inverse. New frame dims are (H x W).
            let (nw, nh) = (h, w);
            let mut out = vec![0u8; buf.len()];
            for y in 0..h {
                for x in 0..w {
                    let src = (y * w + x) * 4;
                    let (nx, ny) = if q == 1 {
                        (y, w - 1 - x)
                    } else {
                        (h - 1 - y, x)
                    };
                    let dst = (ny * nw + nx) * 4;
                    out[dst..dst + 4].copy_from_slice(&buf[src..src + 4]);
                }
            }
            (nw, nh, out)
        }
    }
}

/// True if a line's characters are predominantly RTL-script
/// (Arabic, Hebrew, Syriac, Thaana, NKo).
pub fn rtl_dominant(cps: &str) -> bool {
    let (mut rtl, mut strong) = (0usize, 0usize);
    for ch in cps.chars() {
        let cp = ch as u32;
        let is_rtl = matches!(
            cp,
            0x0590..=0x05FF   // Hebrew
            | 0x0600..=0x06FF // Arabic
            | 0x0750..=0x077F // Arabic Supplement
            | 0x08A0..=0x08FF // Arabic Extended-A
            | 0x0700..=0x074F // Syriac
            | 0x0780..=0x07BF // Thaana
            | 0x07C0..=0x07FF // NKo
            | 0xFB1D..=0xFB4F // Hebrew Presentation Forms
            | 0xFB50..=0xFDFF // Arabic Presentation Forms-A
            | 0xFE70..=0xFEFF // Arabic Presentation Forms-B
        );
        let is_ltr = ch.is_ascii_alphabetic() || ('\u{4e00}'..='\u{9fff}').contains(&ch);
        if is_rtl {
            rtl += 1;
            strong += 1;
        } else if is_ltr {
            strong += 1;
        }
    }
    strong > 0 && rtl as f32 / strong as f32 > 0.5
}

/// One strong RTL codepoint (Arabic/Hebrew families incl. presentation forms).
pub fn is_rtl_char(ch: char) -> bool {
    matches!(ch as u32,
        0x0590..=0x05FF | 0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF
        | 0x0700..=0x074F | 0x0780..=0x07BF | 0x07C0..=0x07FF
        | 0xFB1D..=0xFB4F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
}

/// Visual (x-sorted) line text → logical order via the Unicode BiDi
/// Algorithm. BidiInfo with para_level=None auto-detects the base
/// direction from the first strong character; mixed Latin/RTL lines keep
/// their embedded runs intact.
pub fn bidi_reorder(text: &str) -> String {
    let info = unicode_bidi::BidiInfo::new(text, None);
    info.paragraphs
        .first()
        .map(|p| info.reorder_line(p, 0..text.len()).into_owned())
        .unwrap_or_else(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::engine::PdfChar;

    fn ch(cp: char, x0: f32, y0: f32, x1: f32, y1: f32, angle: f32, size: f32) -> PdfChar {
        PdfChar {
            cp,
            x0,
            y0,
            x1,
            y1,
            size,
            weight: 400,
            flags: 0,
            font: 0,
            angle,
            order: 0,
            dingbat: false,
            rt: false,
            ocr: false,
            spacing_box: None,
        }
    }

    fn page(chars: Vec<PdfChar>) -> PageChars {
        PageChars {
            index: 0,
            width: 200.0,
            height: 400.0,
            chars,
            images: 0,
        }
    }

    #[test]
    fn vertical_page_canonicalizes_to_horizontal() {
        // A vertical-rl CJK page: all glyphs angled at 90°, column running
        // upward (PDF +90 degrees, screen y decreases) at x~150 on a 200x400 page.
        let mut pc = page(vec![
            ch('日', 150.0, 82.0, 162.0, 94.0, 90.0, 12.0),
            ch('本', 150.0, 66.0, 162.0, 78.0, 90.0, 12.0),
            ch('語', 150.0, 50.0, 162.0, 62.0, 90.0, 12.0),
        ]);
        let rotated = canonicalize(&mut pc, &mut []);
        assert_eq!(rotated, Some(270.0));
        // The column must now run left-to-right.
        assert_eq!(pc.chars[0].x0, 306.0);
        assert_eq!(pc.chars[1].x0, 322.0);
        assert_eq!(pc.chars[2].x0, 338.0);
        // Same row: y extents equal.
        assert_eq!(pc.chars[0].y0, pc.chars[1].y0);
        // Page dims must swap (200x400 -> 400x200 for a quarter turn).
        assert_eq!(pc.width, 400.0);
        assert_eq!(pc.height, 200.0);
        assert!(pc.chars.iter().all(|c| c.rt));
    }

    #[test]
    fn upright_vertical_text_reads_down_the_right_column_first() {
        let mut chars = Vec::new();
        for (x, text) in [(150., "これは縦書きの文です。"), (110., "次の段落です。")]
        {
            for (i, cp) in text.chars().enumerate() {
                let y = 30.0 + i as f32 * 12.0;
                chars.push(ch(cp, x, y, x + 10., y + 10., 0., 12.));
            }
        }
        let mut pc = page(chars);
        assert_eq!(canonicalize(&mut pc, &mut []), Some(90.));
        let assembled = crate::pdf::layout::assemble(pc);
        let text: Vec<_> = assembled.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(text, ["これは縦書きの文です。", "次の段落です。"]);
    }

    #[test]
    fn columns_of_full_width_digits_are_not_vertical_prose() {
        let mut chars = Vec::new();
        for x in [150., 110., 70.] {
            for (i, cp) in "１２３４".chars().enumerate() {
                let y = 30. + i as f32 * 12.;
                chars.push(ch(cp, x, y, x + 10., y + 10., 0., 12.));
            }
        }
        assert_eq!(canonicalize(&mut page(chars), &mut []), None);
    }

    #[test]
    fn horizontal_page_is_untouched() {
        let mut pc = page(vec![ch('a', 10.0, 20.0, 16.0, 30.0, 0.0, 10.0)]);
        assert_eq!(canonicalize(&mut pc, &mut []), None);
        assert_eq!(pc.chars[0].x0, 10.0);
        assert!(!pc.chars[0].rt);
    }

    #[test]
    fn bitmap_rotation_matches_frame() {
        // 2x1 image with distinct halves (B=255 left, R=255 right).
        let buf = vec![255u8, 0, 0, 255, 0, 0, 255, 255];
        let (nw, nh, out) = rotate_bitmap_quarters(2, 1, &buf, 2);
        assert_eq!((nw, nh), (2, 1));
        assert_eq!(&out[..4], &[0, 0, 255, 255]);
        assert_eq!(&out[4..8], &[255, 0, 0, 255]);
    }

    #[test]
    fn rtl_detection() {
        assert!(rtl_dominant("مرحبا بالعالم"));
        assert!(!rtl_dominant("hello world"));
        assert!(rtl_dominant("שלום עולם"));
        assert!(!rtl_dominant(""));
    }
}
