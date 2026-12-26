//! Stage 1: chars → lines.
//!
//! Per page: cluster glyphs into visual lines, normalize ligatures and
//! control glyphs, insert spaces from x-gaps (many PDFs emit no space
//! glyphs), and keep word-level x-spans for downstream table geometry.
//!
//! Input coordinates are screen-space (top-left origin, y down, points)
//! as produced by `engine::PdfChar`.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::engine::{PageChars, PdfChar};

#[derive(Clone, Debug)]
pub struct Word {
    pub text: String,
    pub x0: f32,
    pub x1: f32,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub text: String,
    pub words: Vec<Word>,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    /// Dominant font size (by char count), points.
    pub size: f32,
    /// Dominant font weight (by char count); -1 unknown.
    pub weight: i32,
    #[allow(dead_code)]
    pub italic: bool,
    pub mono: bool,
    /// Dominant font family index (into doc fonts).
    #[allow(dead_code)]
    pub font: u16,
    /// Number of glyphs that made this line.
    pub glyphs: usize,
    /// Stream order of the first glyph (stable tie-break for sorting).
    pub order: u32,
    /// Stream order of the hyphen that ends the line. After
    /// [`confirm_hyphens`], only if the next line finishes the split word.
    pub hyphen: Option<u32>,
    pub page: usize,
}

#[derive(Default)]
pub struct PageLines {
    pub index: usize,
    #[allow(dead_code)]
    pub width: f32,
    pub height: f32,
    pub lines: Vec<Line>,
    pub images: usize,
    /// The lines set in columns that shared rows, by `order`: the run of the
    /// stream that wrote each one, and the edges of its column.
    pub columns: HashMap<u32, (usize, f32, f32)>,
    /// Drawn borders, glyph trust and any regions found in rendered pixels.
    pub fusion: Option<crate::pdf::fusion::FusionData>,
}

/// Logical word boundaries can be explicit even when two advances touch.
/// Exclude the synthetic CR/LF controls PDFium puts between runs.
fn word_space(cp: char) -> bool {
    cp == '\t' || (cp.is_whitespace() && !cp.is_control())
}

/// Map unusual glyphs to readable text.
fn normalize_glyph(cp: char, out: &mut String) {
    // Ligatures & friends.
    let repl: &str = match cp {
        '\u{FB00}' => "ff",
        '\u{FB01}' => "fi",
        '\u{FB02}' => "fl",
        '\u{FB03}' => "ffi",
        '\u{FB04}' => "ffl",
        '\u{FB05}' | '\u{FB06}' => "st",
        '\u{2122}' => "™",
        '\u{2026}' => "…",
        '\u{2018}' | '\u{2019}' => "'",
        '\u{201C}' | '\u{201D}' => "\"",
        '\u{2013}' | '\u{2014}' => "-",
        c if word_space(c) => " ",
        _ => "",
    };
    if !repl.is_empty() {
        out.push_str(repl);
        return;
    }
    // Drop soft hyphens mid-text, zero-widths, private use, controls.
    let c = cp as u32;
    let drop = c == 0xAD
        || c == 0x200B
        || c == 0xFEFF
        || (0xE000..=0xF8FF).contains(&c)
        || c < 0x20
        || cp == '\u{FFFD}';
    if !drop {
        out.push(cp);
    }
}

/// Assemble horizontal lines in the canonical page frame.
pub fn assemble(page: PageChars) -> PageLines {
    let mut chars: Vec<&PdfChar> = page
        .chars
        .iter()
        .filter(|c| {
            let a = c.angle.abs();
            // Clean horizontal text only. Drop dummy glyphs (CR/LF,
            // size-1 decorations) and dingbat-font glyphs (checkboxes,
            // seals : pictures, not text). Real space glyphs kept at
            // any size.
            a < 30.0 && c.cp != '\0' && (c.cp == ' ' || c.size >= 2.0) && !c.dingbat
        })
        .collect();

    let mut out = PageLines {
        index: page.index,
        width: page.width,
        height: page.height,
        lines: Vec::new(),
        images: page.images,
        columns: HashMap::new(),
        fusion: None,
    };

    if chars.is_empty() {
        return out;
    }

    // Note: vertical text (bucketed out above) is currently not rendered;
    // the orchestrator flags it when /.-ratio is significant.

    // The stream order at which each run of text after the first starts.
    let runs: Vec<u32> = chars
        .windows(2)
        .filter(|w| w[1].y1 < w[0].y1 - 1.5 * w[0].size.max(w[1].size))
        .map(|w| w[1].order)
        .collect();

    // Baseline clustering: the glyph-box BOTTOM is the invariant anchor
    // across tight/full charbox metrics : centers drift 1-3pt between
    // kerned fragments and punctuation descenders on the same physical
    // line, which scrambled reading order when clustering on centers.
    chars.sort_by(|a, b| {
        a.y1.total_cmp(&b.y1)
            .then(a.x0.total_cmp(&b.x0))
            .then(a.order.cmp(&b.order))
    });

    let mut lines: Vec<Vec<&PdfChar>> = Vec::new();
    let mut cur: Vec<&PdfChar> = Vec::new();
    let mut cur_bl = f32::NAN;
    let mut cur_size = 0f32;
    // Tolerance: half the smaller font size, at least 1.5pt.
    let peek = crate::config::cfg().debug.pdf_chars;
    for c in chars {
        if peek {
            crate::diag!(
                "stream y1={:6.1} cp={:?} s={:4.1} x0={:6.1} x1={:6.1}",
                c.y1,
                c.cp,
                c.size,
                c.x0,
                c.x1
            );
        }
        if cur.is_empty() {
            cur.push(c);
            cur_bl = c.y1;
            cur_size = c.size;
            continue;
        }
        // Tolerance: half the LARGER size in play. Comparing against
        // the SMALLER size would let a tiny glyph collapse tolerance.
        let tol = (0.5 * cur_size.max(c.size)).max(1.5);
        if (c.y1 - cur_bl).abs() <= tol {
            cur.push(c);
            // running baseline average keeps clusters tight
            cur_bl = (cur_bl * (cur.len() as f32 - 1.0) + c.y1) / cur.len() as f32;
        } else {
            if peek {
                crate::diag!(
                    "--- split at y1={:6.1} cp={:?} (tol {tol:.1}) ---",
                    c.y1,
                    c.cp
                );
            }
            lines.push(std::mem::take(&mut cur));
            cur.push(c);
            cur_bl = c.y1;
            cur_size = c.size;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }

    let mut rows: Vec<Vec<&PdfChar>> = Vec::new();
    for cluster in lines {
        // Duplicate-layer split: two text runs sharing a baseline band
        // with overlapping x-ranges (print overlays/shadow layers) zip
        // when x-sorted. Split bi-modal-size clusters into sub-lines.
        for cluster in split_duplicate_layers(cluster) {
            // Layers drawn on top of each other at one baseline (a figure
            // label over its caption, fake bold) are separated before the
            // x-sort: sorting merges them into one interleaved line.
            rows.extend(dedupe_exact_layers(split_overlaid_layers(cluster)));
        }
    }
    for row in &mut rows {
        row.sort_by(|a, b| a.x0.total_cmp(&b.x0).then(a.order.cmp(&b.order)));
    }
    let columns = if runs.is_empty() || rows.len() < 10 {
        Columns::new()
    } else {
        split_columns(&mut rows, &runs, page.height)
    };

    // Materialize each row into a Line (drop empty-text artifacts:
    // space glyphs / kern dummies produce geometry but no text).
    for row in rows {
        let mut line = build_line(&row, page.index);
        if line.text.trim().is_empty() {
            continue;
        }
        if columns.is_empty() {
            out.lines.push(line);
            continue;
        }
        // The line goes with the run that wrote most of it.
        let mut text: Vec<_> = row.iter().filter(|c| !c.cp.is_whitespace()).collect();
        text.sort_by_key(|c| c.order);
        let run = (text.get(text.len() / 2)).map_or(0, |c| run_of(&runs, c.order));
        text.retain(|c| run_of(&runs, c.order) == run);
        let x0 = text.iter().fold(f32::MAX, |x, c| x.min(c.x0));
        let x1 = text.iter().fold(f32::MIN, |x, c| x.max(c.x1));
        if let Some((x0, x1)) = column_of(&columns, run, (x0, x1), line.size) {
            line.order = text.first().map_or(line.order, |c| c.order);
            // Not the hyphen of the other column.
            line.hyphen = line.hyphen.filter(|&h| run_of(&runs, h) == run);
            out.columns.insert(line.order, (run, x0, x1));
        }
        out.lines.push(line);
    }
    out
}

/// The part of a row that one run of the stream wrote. A run ends where the
/// stream goes back up the page.
struct Piece {
    run: usize,
    /// Index of its first glyph in the row.
    start: usize,
    x0: f32,
    x1: f32,
    size: f32,
    /// Its widest inner gap.
    gap: f32,
    /// Where the previous line of the same run ends.
    above: f32,
    /// Wide columns of fixed-width numbers still belong to their rows.
    has_letters: bool,
}

/// The left and right edges of the columns that each run wrote.
type Columns = HashMap<usize, Vec<(f32, f32)>>;

fn run_of(runs: &[u32], order: u32) -> usize {
    runs.partition_point(|&start| start <= order)
}

/// The column of the run that holds this text, give or take a letter.
fn column_of(columns: &Columns, run: usize, x: (f32, f32), size: f32) -> Option<(f32, f32)> {
    let mut edges = columns.get(&run)?.iter().copied();
    edges.find(|&(x0, x1)| x.0 >= x0 - size && x.1 <= x1 + size)
}

/// Cut the rows that two columns of text share, and return the runs that
/// wrote them, with the left and right edges of each column in the run: one
/// that goes down the right column can go on down the left one, under a table.
///
/// The stream writes one column to its foot and goes back up for the other,
/// but goes from cell to cell along a table row. A table can also be written
/// column by column: its lines end where the cell does, while a line of prose
/// ends because the next word does not fit.
///
/// Failure modes, stated: columns that share fewer than ten rows, or that the
/// stream writes row by row across the page, stay joined. Columns written out
/// of order read in that order. A borderless table of full-width prose can
/// still look like two columns.
fn split_columns(rows: &mut Vec<Vec<&PdfChar>>, runs: &[u32], height: f32) -> Columns {
    let mut above = vec![f32::MAX; runs.len() + 1];
    let mut pieces: Vec<Vec<Piece>> = Vec::with_capacity(rows.len());
    for row in rows.iter() {
        let mut line: Vec<Piece> = Vec::new();
        for (start, c) in row.iter().enumerate() {
            if c.cp.is_whitespace() {
                continue;
            }
            let run = run_of(runs, c.order);
            match line.last_mut() {
                Some(p) if p.run == run => {
                    p.gap = p.gap.max(c.x0 - p.x1);
                    p.x1 = p.x1.max(c.x1);
                    if !p.has_letters {
                        p.has_letters = c.cp.is_alphabetic();
                    }
                }
                _ => line.push(Piece {
                    run,
                    start,
                    x0: c.x0,
                    x1: c.x1,
                    size: c.size,
                    gap: 0.0,
                    above: above[run],
                    has_letters: c.cp.is_alphabetic(),
                }),
            }
        }
        for p in &line {
            // A line with a wide gap is a row of cells: nothing flows from it.
            above[p.run] = if p.gap < 1.5 * p.size { p.x1 } else { f32::MIN };
        }
        pieces.push(line);
    }
    let gutter = |w: &[Piece]| w[1].x0 - w[0].x1 >= 0.7 * w[0].size;
    let mut pairs: BTreeMap<(usize, usize), [Vec<&Piece>; 2]> = BTreeMap::new();
    for w in pieces.iter().flat_map(|line| line.windows(2)) {
        if gutter(w) {
            let [left, right] = pairs.entry((w[0].run, w[1].run)).or_default();
            left.push(&w[0]);
            right.push(&w[1]);
        }
    }
    // Ten lines or more, wider than a cell, most of them after a full line.
    let is_prose = |side: &Vec<&Piece>| {
        if side.len() < 10 || side.iter().filter(|p| p.has_letters).count() * 2 < side.len() {
            return false;
        }
        let edge = side.iter().fold(f32::MIN, |x, p| x.max(p.x1));
        let width: f32 = side.iter().map(|p| (p.x1 - p.x0) / p.size).sum();
        let room = side.iter().filter(|p| edge - p.above >= 3.0 * p.size);
        width >= 12.0 * side.len() as f32 && room.count() * 2 < side.len()
    };
    pairs.retain(|_, sides| sides.iter().all(is_prose));
    if pairs.is_empty() {
        return Columns::new();
    }
    let mut columns = Columns::new();
    for side in pairs.values().flatten() {
        let edges = side.iter().fold((f32::MAX, f32::MIN), |(x0, x1), p| {
            (x0.min(p.x0), x1.max(p.x1))
        });
        columns.entry(side[0].run).or_default().push(edges);
    }
    // One piece lies in its column, and the other past the edge of it.
    let apart = |p: &Piece, o: &Piece| {
        column_of(&columns, p.run, (p.x0, p.x1), p.size)
            .is_some_and(|(x0, x1)| o.x1 <= x0 || o.x0 >= x1)
    };
    let has_letters = |part: &[&PdfChar]| part.iter().any(|c| c.cp.is_alphabetic());
    let mut cut = Vec::new();
    for (row, line) in rows.iter_mut().zip(&pieces) {
        for w in line.windows(2).rev() {
            let (left, right) = row.split_at(w[1].start);
            // At the head and foot of the page, half a running head no longer
            // repeats, and a number alone reads as the number of the page.
            let splits = if left[0].y1 > height * 0.10 && left[0].y0 < height * 0.92 {
                apart(&w[0], &w[1]) || apart(&w[1], &w[0])
            } else {
                pairs.contains_key(&(w[0].run, w[1].run)) && has_letters(left) && has_letters(right)
            };
            if gutter(w) && splits {
                cut.push(row.split_off(w[1].start));
            }
        }
    }
    rows.append(&mut cut);
    columns
}

/// Split a cluster into at most two sub-clusters by size proximity
/// when glyph sizes are bi-modal with strong x-overlap. Otherwise
/// returns the cluster unchanged (single-element vec).
fn split_duplicate_layers(cluster: Vec<&PdfChar>) -> Vec<Vec<&PdfChar>> {
    if cluster.len() < 6 {
        return vec![cluster];
    }
    // Dominant sizes at quarter-point resolution.
    let mut votes: Vec<(u32, usize)> = Vec::new();
    for c in &cluster {
        let q = (c.size * 4.0).round().max(1.0) as u32;
        match votes.iter_mut().find(|(v, _)| *v == q) {
            Some(e) => e.1 += 1,
            None => votes.push((q, 1)),
        }
    }
    votes.sort_by_key(|(_, n)| usize::MAX - n);
    if votes.len() < 2 {
        return vec![cluster];
    }
    let (s1q, _n1) = votes[0];
    let (s2q, n2) = votes[1];
    let (s1, s2) = (s1q as f32 / 4.0, s2q as f32 / 4.0);
    // Both sizes must represent a substantial share and differ clearly.
    if n2 * 4 < cluster.len() {
        return vec![cluster];
    }
    if (s1 - s2).abs() < 0.35 * s1.max(s2) {
        return vec![cluster];
    }
    // X-overlap of the two size groups must be substantial. Keeping
    // inline-size-mixed text (sub/superscripts, initials) intact is
    // the whole point of this gate.
    let (a, b) = if s1 > s2 { (s1, s2) } else { (s2, s1) };
    let near = |c: &&PdfChar, s: f32| (c.size - s).abs() <= 0.2 * s;
    let (mut g1x0, mut g1x1, mut g2x0, mut g2x1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for c in &cluster {
        if near(c, a) {
            g1x0 = g1x0.min(c.x0);
            g1x1 = g1x1.max(c.x1);
        } else if near(c, b) {
            g2x0 = g2x0.min(c.x0);
            g2x1 = g2x1.max(c.x1);
        }
    }
    if g1x1 <= g1x0 || g2x1 <= g2x0 {
        return vec![cluster];
    }
    let inter = (g1x1.min(g2x1) - g1x0.max(g2x0)).max(0.0);
    let union = g1x1.max(g2x1) - g1x0.min(g2x0);
    if union <= 0.0 || inter / union < 0.35 {
        return vec![cluster];
    }
    let (g1, g2): (Vec<&PdfChar>, Vec<&PdfChar>) = cluster
        .into_iter()
        .partition(|c| (c.size - a).abs() <= 0.2 * a);
    if g1.len() < 2 || g2.len() < 2 {
        return vec![g1.into_iter().chain(g2).collect()];
    }
    vec![g1, g2]
}

fn build_line(cluster: &[&PdfChar], page_index: usize) -> Line {
    let mut text = String::with_capacity(cluster.len());
    let mut words: Vec<Word> = Vec::new();
    let (mut lx0, mut ly0, mut lx1, mut ly1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);

    // Adaptive gap baseline: medians of positive inter-glyph gaps make
    // the word-break threshold robust to letterspaced text (forms,
    // small-caps) where every advance is stretched uniformly.
    let mut g: Vec<f32> = Vec::new();
    // Real glyphs only. Space glyphs are SPLIT INTO TWO KINDS:
    //  - "real spaces": an actual drawn space claiming advance width
    //    (word boundary : Korean, Devanagari, CJK↔Latin junctions)
    //  - decorations: near-zero-width run markers, invisible.
    // Distinguisher is measured WIDTH, not presence.
    let space_width_real =
        |c: &&PdfChar| (c.spacing_x().1 - c.spacing_x().0) > 0.18 * c.size.max(2.0);
    let reals: Vec<&&PdfChar> = cluster
        .iter()
        .filter(|c| c.cp != ' ' || space_width_real(c))
        .collect();
    for w in reals.windows(2) {
        g.push(w[1].spacing_x().0 - w[0].spacing_x().1);
    }
    g.retain(|x| *x > 0.01);
    g.sort_by(|a, b| a.total_cmp(b));
    // The median baseline samples ink-box gaps, where glyphs inside a word
    // keep positive side-bearing gaps. Loose boxes of adjacent glyphs abut
    // (gap ~0, dropped above), which would leave only word and column gaps
    // in the sample and lift `1.4 * med_gap` above them. The per-line
    // word-space estimate and the break decision stay on loose gaps.
    let mut ink_gaps: Vec<f32> = reals
        .windows(2)
        .map(|w| w[1].x0 - w[0].x1)
        .filter(|x| *x > 0.01)
        .collect();
    ink_gaps.sort_by(|a, b| a.total_cmp(b));
    let med_gap = ink_gaps.get(ink_gaps.len() / 2).copied().unwrap_or(0.0);
    // The gap a word space makes on THIS line (see `word_space_threshold`):
    // a font-size fraction alone splits numbers and citations apart
    // ("[1 8]", "41 .8") in LaTeX-set PDFs, where a kern gap inside a
    // token is wider than 0.16 em.
    let mut size_count: Vec<(u32, f32, usize)> = Vec::new();
    for c in &reals {
        let q = (c.size * 4.0).round() as u32;
        match size_count.iter_mut().find(|(v, _, _)| *v == q) {
            Some(e) => e.2 += 1,
            None => size_count.push((q, c.size, 1)),
        }
    }
    let dominant_size = size_count
        .iter()
        .max_by_key(|(_, _, n)| *n)
        .map(|(_, s, _)| *s);
    let space_gap = dominant_size.map(|s| word_space_threshold(&g, s));

    // Decoration-space x-positions within this line (Chromium prints
    // these at font-run boundaries; used as break evidence for small
    // Latin gaps such as word-boundaries it inserted spacing at).
    let mut decor_spaces: Vec<f32> = cluster
        .iter()
        .filter(|c| c.cp == ' ')
        .map(|c| (c.x0 + c.x1) * 0.5)
        .filter(|x| x.is_finite())
        .collect();
    decor_spaces.sort_unstable_by(f32::total_cmp);

    // Dominant stats by glyph count.
    let mut weight_votes: Vec<(i32, usize)> = Vec::new();
    let mut font_votes: Vec<(u16, usize)> = Vec::new();
    let mut mono_glyphs = 0usize;
    let mut italic_glyphs = 0usize;

    let mut word_x0 = f32::NAN;
    let mut prev_x1 = 0f32;
    let mut prev_spacing_x1 = 0f32;
    let mut prev_size = 10f32;
    let mut prev_cp = '\0';
    let mut glyph_count = 0usize;

    for (i, c) in reals.iter().enumerate() {
        lx0 = lx0.min(c.x0);
        ly0 = ly0.min(c.y0);
        lx1 = lx1.max(c.x1);
        ly1 = ly1.max(c.y1);

        // Space insertion: script-aware + statistics-aware (real glyph
        // gaps only : decorations are out of `reals`).
        if i > 0 {
            let gap = c.spacing_x().0 - prev_spacing_x1;
            let widen = 0.16 * prev_size;
            let adaptive = (1.4 * med_gap).max(widen);
            // The line's own word-space width, when it is measurable.
            let spaced = space_gap.unwrap_or(adaptive).max(adaptive);
            // A narrow glyph (full stop, comma, bracket) carries most of its
            // advance as side bearing, so the ink gap beside it is wider than
            // the geometry means. Discount the bearing before comparing, or
            // "google.com" reads as "google . com" and "41.8" as "41 .8".
            let bearing = if small_ink(prev_cp) || small_ink(c.cp) {
                0.08 * prev_size.max(c.size)
            } else {
                0.0
            };
            let ink = gap - bearing;
            // Script-aware pairing. "Spaceless pairs" never break inside a
            // run: Han/Kana (and Yi) have no word spaces at all;
            // Devanagari words are conjunct clusters where font-run
            // boundaries fake gaps. Hangul IS space-using (Korean) and
            // rides the Latin thresholds.
            let pair_cjk = is_han_kana(prev_cp) && is_han_kana(c.cp);
            let pair_deva = is_devanagari(prev_cp) && is_devanagari(c.cp);
            let mix_cjk = is_han_kana(prev_cp) || is_han_kana(c.cp);
            // The gap's left edge never moves backwards. Skip decorations
            // to its left without scanning the whole line per glyph.
            let from = decor_spaces.partition_point(|&sx| sx <= prev_spacing_x1 - 0.5);
            let decor = decor_spaces
                .get(from)
                .is_some_and(|&sx| sx < c.spacing_x().0 + 0.5);
            // Close the word BEFORE a space so the geometry measures
            // just the word. Normalization alone loses all but its last
            // token when a table cell contains a non-breaking space.
            // If glyphs touch within each cell (as in OCR), the only
            // measurable gap is the gutter. It cannot set its own threshold.
            let gutter = c.ocr && gap > prev_size.max(c.size);
            let break_here = if word_space(c.cp) || gutter {
                true
            } else if pair_cjk {
                false
            } else if pair_deva {
                gap > (2.0 * med_gap).max(0.06 * prev_size)
            } else if mix_cjk {
                gap > 0.55 * prev_size || (decor && gap > 0.10 * prev_size)
            } else {
                ink > spaced || (decor && ink > 0.10 * prev_size)
            };
            if break_here {
                // Close the current word.
                if !word_x0.is_nan() {
                    let wtext = take_last_word(&mut text);
                    words.push(Word {
                        text: wtext,
                        x0: word_x0,
                        x1: prev_x1,
                    });
                    word_x0 = f32::NAN;
                }
                text.push(' ');
            }
        }
        glyph_count += 1;

        match weight_votes.iter_mut().find(|(w, _)| *w == c.weight) {
            Some(e) => e.1 += 1,
            None => weight_votes.push((c.weight, 1)),
        }
        match font_votes.iter_mut().find(|(f, _)| *f == c.font) {
            Some(e) => e.1 += 1,
            None => font_votes.push((c.font, 1)),
        }
        if c.flags & (super::sys::FONT_FIXED_PITCH | super::engine::DONSETCH_MONO_HINT) != 0 {
            mono_glyphs += 1;
        }
        if c.flags & super::sys::FONT_ITALIC != 0 {
            italic_glyphs += 1;
        }

        let before = text.len();
        normalize_glyph(c.cp, &mut text);
        if word_x0.is_nan() && before < text.len() && !text.ends_with(' ') {
            word_x0 = c.x0;
        }
        prev_x1 = c.x1.max(prev_x1);
        prev_spacing_x1 = if i == 0 {
            c.spacing_x().1
        } else {
            c.spacing_x().1.max(prev_spacing_x1)
        };
        prev_size = c.size;
        prev_cp = c.cp;
    }
    if !word_x0.is_nan() {
        let wtext = take_last_word(&mut text);
        words.push(Word {
            text: wtext,
            x0: word_x0,
            x1: lx1,
        });
    }

    // Collapse runs of spaces and trim.
    let text = collapse_spaces(&text);
    if crate::config::cfg().debug.pdf_words {
        crate::diag!(
            "[words] {:?} -> {:?}",
            text,
            words.iter().map(|w| &w.text).collect::<Vec<_>>()
        );
    }
    // BiDi: the stream is VISUAL order; any strong RTL char means the line
    // needs logical-ordering. Latin-only lines are an identity pass.
    let (text, words) = if text.chars().any(super::rotate::is_rtl_char) {
        let mut w = words;
        w.reverse();
        (super::rotate::bidi_reorder(&text), w)
    } else {
        (text, words)
    };
    // Words track the pre-collapse text spans; text cleanup is cosmetic.

    size_count.sort_by_key(|(_, _, n)| usize::MAX - n);
    weight_votes.sort_by_key(|(_, n)| usize::MAX - n);
    font_votes.sort_by_key(|(_, n)| usize::MAX - n);

    Line {
        glyphs: glyph_count.max(1),
        size: size_count.first().map(|(_, s, _)| *s).unwrap_or(10.0),
        weight: weight_votes.first().map(|(w, _)| *w).unwrap_or(-1),
        italic: italic_glyphs * 2 >= glyph_count.max(1),
        mono: mono_glyphs * 2 >= glyph_count.max(1),
        font: font_votes.first().map(|(f, _)| *f).unwrap_or(0),
        order: reals.first().map(|c| c.order).unwrap_or(0),
        hyphen: reals.last().filter(|c| c.cp == '\u{2}').map(|c| c.order),
        page: page_index,
        text,
        words,
        x0: lx0,
        y0: ly0,
        x1: lx1,
        y1: ly1,
    }
}

/// Keep [`Line::hyphen`] only where the next line finishes the split word.
///
/// PDFium reports the hyphen of "defer-ence" and the one of "well-known" as
/// the same U+0002. The document is the evidence: elsewhere it prints the
/// word whole, and never with the hyphen.
///
/// Failure modes: "re-" / "sign" becomes "resign" in a document that prints
/// "resign" and never "re-sign". A word stays split when the document never
/// prints it whole, or splits it across two blocks or table cells.
pub fn confirm_hyphens(pages: &mut [Vec<Line>]) {
    if !pages.iter().flatten().any(|line| line.hyphen.is_some()) {
        return;
    }
    let edge = |c: char| !c.is_alphabetic();
    // Treat printed hyphens and nonbreaking hyphens as ASCII "-" only
    // when checking the evidence. Leave the extracted text intact.
    let words: HashSet<String> = pages
        .iter()
        .flatten()
        .flat_map(|l| l.text.split(' '))
        .map(|w| {
            let w = w.trim_matches(edge).to_lowercase();
            if w.contains(['\u{2010}', '\u{2011}']) {
                w.replace(['\u{2010}', '\u{2011}'], "-")
            } else {
                w
            }
        })
        .collect();
    let hyphenated: Vec<_> = words.iter().filter(|w| w.contains('-')).collect();
    // The same word can break dozens of times in a long document.
    let mut decisions = HashMap::new();
    for lines in pages {
        for i in 0..lines.len() {
            let Some(hyphen) = lines[i].hyphen else {
                continue;
            };
            let finished = lines.get(i + 1).is_some_and(|next| {
                let left = lines[i].text.rsplit(' ').next().unwrap_or_default();
                let left = left.trim_start_matches(edge);
                let right = next.text.split(' ').next().unwrap_or_default();
                let right = right.trim_end_matches(edge);
                // The next line can belong to another column: the rest of
                // the word follows its hyphen in the stream. After "UN-", "e-"
                // or a superscript, the hyphen does not split a word.
                if hyphen.checked_add(1) != Some(next.order)
                    || left.chars().nth(1).is_none()
                    || !left.ends_with(char::is_lowercase)
                    || !right.starts_with(char::is_lowercase)
                {
                    return false;
                }
                // Keep the break position distinct in multi-hyphen words.
                let parts = (left.to_lowercase(), right.to_lowercase());
                *decisions.entry(parts).or_insert_with_key(|(left, right)| {
                    let split = format!("{left}-{right}");
                    words.contains(&format!("{left}{right}"))
                        && !hyphenated.iter().any(|w| w.contains(&split))
                })
            });
            if !finished {
                lines[i].hyphen = None;
            }
        }
    }
}

/// Split a baseline cluster into the separate text layers drawn on top of
/// one another: a figure label over its caption, a shadowed headline, fake
/// bold (the same string inked several times a hair apart).
///
/// The stream is the evidence. A line of text advances to the right as the
/// stream emits it; the same baseline starting again well to the LEFT of the
/// last glyph means a second run was drawn over the first, and sorting the
/// whole cluster by x zips the two into one interleaved line
/// ("AInttpenutito-nI nVipsuuatli…"). Parts whose spans do not overlap are
/// not layers (a kern-back inside one run): they are rejoined.
fn split_overlaid_layers(cluster: Vec<&PdfChar>) -> Vec<Vec<&PdfChar>> {
    if cluster.len() < 4 {
        return vec![cluster];
    }
    let mut by_order = cluster;
    by_order.sort_by_key(|c| c.order);
    let mut parts: Vec<Vec<&PdfChar>> = Vec::new();
    let mut cur: Vec<&PdfChar> = Vec::new();
    for c in by_order {
        if let Some(prev) = cur.last() {
            let size = prev.size.max(c.size).max(2.0);
            if c.x0 < prev.x0 - 1.5 * size {
                parts.push(std::mem::take(&mut cur));
            }
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    if parts.len() < 2 {
        return parts;
    }
    let span = |p: &[&PdfChar]| {
        p.iter()
            .fold((f32::MAX, f32::MIN), |(a, b), c| (a.min(c.x0), b.max(c.x1)))
    };
    let (x0, x1) = span(&parts[0]);
    let overlapping = parts
        .iter()
        .filter(|p| {
            let (a, b) = span(p);
            a < x1 && b > x0 && p.len() >= 2
        })
        .count();
    if overlapping < 2 {
        // Not layers: hand the cluster back whole, in stream order.
        return vec![parts.into_iter().flatten().collect()];
    }
    parts
}

/// Fake bold inks the same string several times a fraction of a hair apart;
/// only one copy is text. Exact repeats of a layer are dropped, keeping the
/// widest copy.
fn dedupe_exact_layers(parts: Vec<Vec<&PdfChar>>) -> Vec<Vec<&PdfChar>> {
    let text = |p: &[&PdfChar]| -> String {
        p.iter()
            .map(|c| c.cp)
            .filter(|c| !c.is_whitespace())
            .collect()
    };
    let mut out: Vec<Vec<&PdfChar>> = Vec::new();
    for part in parts {
        let t = text(&part);
        if !t.is_empty()
            && out.iter().any(|kept| {
                let k = text(kept);
                k == t && kept.len() >= part.len()
            })
        {
            continue;
        }
        out.push(part);
    }
    out
}

/// The gap (in points) above which a gap separates two words on this line.
///
/// A fixed fraction of the font size cannot tell a kern gap from a word
/// space: LaTeX sets "41.8" and "[18]" with gaps of 0.15–0.16 em, while its
/// word spaces measure 0.25–0.60 em — and a letterspaced heading inverts
/// that. The line's own gaps are a two-class sample, so split them with a
/// one-dimensional k-means seeded at the 10th and 90th percentiles, and take
/// the class boundary only when the two classes are clearly distinct (the
/// upper class at least twice the lower, and at least a real space wide).
/// A line with no word spaces does not qualify, and falls back to the
/// typographic norm: a word space is about a fifth of the em.
fn word_space_threshold(sorted_gaps: &[f32], size: f32) -> f32 {
    let floor = 0.14 * size;
    let ceil = 0.55 * size;
    let fallback = (0.20 * size).clamp(floor, ceil);
    if sorted_gaps.len() < 12 {
        return fallback;
    }
    let (mut lo, mut hi) = (
        sorted_gaps[sorted_gaps.len() / 10],
        sorted_gaps[sorted_gaps.len() * 9 / 10],
    );
    if hi <= lo {
        return fallback;
    }
    let mut nh = 0usize;
    for _ in 0..10 {
        let (mut sl, mut sh, mut nl) = (0f32, 0f32, 0usize);
        nh = 0;
        for &g in sorted_gaps {
            if (g - lo).abs() <= (g - hi).abs() {
                sl += g;
                nl += 1;
            } else {
                sh += g;
                nh += 1;
            }
        }
        if nl == 0 || nh == 0 {
            return fallback;
        }
        lo = sl / nl as f32;
        hi = sh / nh as f32;
    }
    // A handful of wide gaps is not a word-space class: `nh >= 3` keeps a
    // table row's column gaps (which are not spaces) out of the estimate.
    if nh >= 3 && hi >= 2.0 * lo && hi >= floor {
        // Anchor on the space class rather than the midpoint: a kern gap can
        // come within a hair of a squeezed word space (LaTeX's "41.8" kerns
        // at 0.16 em, its spaces at 0.25), so the boundary has to sit below
        // the smallest real space, not halfway to the kern mean.
        let mut upper: Vec<f32> = sorted_gaps
            .iter()
            .copied()
            .filter(|g| *g >= (lo + hi) / 2.0)
            .collect();
        upper.sort_by(|a, b| a.total_cmp(b));
        let space = upper.get(upper.len() / 2).copied().unwrap_or(hi);
        let t = lo + 0.85 * (space - lo);
        if t > floor && t < ceil {
            return t;
        }
    }
    fallback
}

/// Glyphs whose ink is a small mark inside a wide advance: the space
/// around them is mostly side bearing, not word spacing.
fn small_ink(cp: char) -> bool {
    matches!(
        cp,
        '.' | ','
            | ':'
            | ';'
            | '!'
            | '?'
            | '\''
            | '"'
            | '('
            | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '\u{2026}'
            | '\u{2019}'
            | '\u{201C}'
            | '\u{201D}'
    )
}

/// Han + Kana + fullwidth CJK forms (no word spaces in these scripts).
pub(super) fn is_han_kana(cp: char) -> bool {
    let c = cp as u32;
    matches!(c,
        0x2E80..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF | 0xF900..=0xFAFF | 0xFF00..=0xFF65
        | 0x20000..=0x2FA1F)
}

/// Devanagari (Hindi, Nepali, Sanskrit, Marathi) + Vedic extensions.
fn is_devanagari(cp: char) -> bool {
    matches!(cp as u32, 0x0900..=0x097F | 0x1CD0..=0x1CFF | 0xA800..=0xA8FF)
}

/// Split off the last whitespace-separated word. Read-only on `text`:
/// trailing whitespace is skipped BEFORE locating the word start
/// (real-space glyphs in the stream make trailing spaces common).
#[allow(clippy::ptr_arg)]
fn take_last_word(text: &mut String) -> String {
    let end = text
        .char_indices()
        .rev()
        .find(|(_, c)| !c.is_whitespace())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let start = text[..end]
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    text[start..end].to_string()
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut ws = false;
    for c in s.chars() {
        if c == ' ' {
            ws = true;
        } else {
            if ws && !out.is_empty() {
                out.push(' ');
            }
            ws = false;
            out.push(c);
        }
    }
    out
}
