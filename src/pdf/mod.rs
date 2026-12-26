//! DonSheet : the PDF extraction engine.
//!
//! Bytes in, DonSift blocks out. See `design/pdf.md` for the full
//! architecture. This module owns: the PDFium FFI boundary (`sys` +
//! `engine`), the geometry pipeline (line assembly, reading order,
//! furniture), semantic block classification, and the honest-flag
//! detection (encrypted / scanned / corrupt / vertical).
//!
//! Sibling naming: DonShadow fetches the bytes, DonSheet reads them.

pub mod blocks;
pub mod engine;
pub mod forms;
pub mod fusion;
pub mod layout;
pub mod ocr;
pub mod pixels;
pub mod reading;
pub mod rotate;
pub mod sys;
pub mod tables;
pub mod worker;

use crate::extract::blocks::Block;
use crate::extract::metadata::Meta;

pub use engine::{LoadError, OutlineItem};

/// Maximum PDF bytes admitted to the worker and parser.
fn input_limit() -> u64 {
    (crate::config::cfg().fetch.pdf_max_mb as u64) << 20
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum PdfFailure {
    Encrypted,
    Corrupt(String),
    TooLarge(usize),
    NotPdf,
}

impl std::fmt::Display for PdfFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PdfFailure::Encrypted => write!(f, "pdf: encrypted document (password required)"),
            PdfFailure::Corrupt(msg) => write!(f, "pdf: {msg}"),
            PdfFailure::TooLarge(n) => write!(f, "pdf: document exceeds size limit ({n} bytes)"),
            PdfFailure::NotPdf => write!(f, "pdf: bytes do not look like a PDF"),
        }
    }
}

impl std::error::Error for PdfFailure {}

/// What a fully-parsed PDF yields: blocks + trust metadata.
#[allow(dead_code)] // outline/page_count/lang/images/fonts wire into MCP meta
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ParsedPdf {
    pub blocks: Vec<Block>,
    pub meta: Meta,
    pub outline: Vec<OutlineItem>,
    pub page_count: usize,
    /// Pages attempted before the configured page cap.
    pub pages_attempted: usize,
    /// Attempted pages skipped because their text exceeded the per-page limit.
    pub oversized_pages: usize,
    /// Loaded pages whose scan or broken text layer still needs OCR.
    pub unread_pages: usize,
    /// Agent-visible notes (scanned pages, unsupported lanes...).
    pub notes: Vec<String>,
    /// Language code ("en", "ja", ...), best-effort.
    pub lang: String,
    /// Full language fingerprints for focus/tokenization reuse.
    pub lang_info: crate::extract::language::LanguageInfo,
    pub images: usize,
    pub fonts: Vec<String>,
    /// Per-page extraction stats. Block merging deliberately
    /// flows paragraphs across page breaks for reading
    /// continuity : this is where page boundaries (and
    /// per-page text trust) are preserved instead.
    pub pages_meta: Vec<PageMeta>,
}

/// One page's extraction outcome, surfaced to the agent.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct PageMeta {
    /// 0-based page index.
    pub page: usize,
    /// Visible chars extracted from this page.
    pub chars: usize,
    /// True when the text came from OCR, not the text layer.
    pub ocr: bool,
    /// 0.0..1.0 text trust: glyph-layer trust (non-PUA ratio)
    /// or OCR mean confidence for OCR pages.
    pub confidence: f32,
}

/// Normalize a PDF date ("D:20260525080808+00'00'") to YYYY-MM-DD.
fn pdf_date(raw: &Option<String>) -> Option<String> {
    let r = raw.as_ref()?;
    let d = r.strip_prefix("D:").unwrap_or(r);
    // Check the bytes, not a str slice: the Info dict is
    // producer-controlled and a localized date puts a multibyte
    // char inside the first 8 bytes, where `d[..8]` would panic.
    // All-ASCII-digit bytes make the slices below boundary-safe.
    let leading_digits = d
        .as_bytes()
        .get(..8)
        .is_some_and(|b| b.iter().all(u8::is_ascii_digit));
    if leading_digits {
        Some(format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..8]))
    } else if r.trim().is_empty() {
        None
    } else {
        Some(r.clone())
    }
}

/// Parse `bytes` into DonSift blocks with full honesty flags.
pub fn parse(bytes: &[u8]) -> Result<ParsedPdf, PdfFailure> {
    parse_with(bytes, crate::config::cfg().fetch.pdf_max_pages)
}

/// `parse` with the per-document page cap chosen by the caller.
pub(crate) fn parse_with(bytes: &[u8], max_pages: usize) -> Result<ParsedPdf, PdfFailure> {
    if bytes.len() as u64 > input_limit() {
        return Err(PdfFailure::TooLarge(bytes.len()));
    }

    let opts = engine::LoadOpts {
        want_pixels: true,
        want_forms: true,
        dpi: 96.0,
        max_pages,
    };
    let mut pages: Vec<layout::PageLines> = Vec::new();
    let mut raw_chars_total = 0usize;
    let mut all_widgets: Vec<(usize, forms::FormWidget)> = Vec::new();
    let mut rotated_pages = 0usize;
    let mut page_rotations: std::collections::HashMap<usize, f32> =
        std::collections::HashMap::new();
    let (raw, ()) = match engine::load_document(bytes, &opts, |input| {
        let engine::PageInput {
            chars,
            bitmap,
            widgets,
        } = input;
        raw_chars_total += chars.chars.len();
        // Trust audit BEFORE canonicalization (rotation does not change it,
        // but freeze the conceptual order: audit the raw stream).
        let trust = fusion::glyph_trust(&chars);
        // Orientation canonicalization: one pipeline for every frame.
        let mut chars = chars;
        let rot = rotate::canonicalize(&mut chars);
        if let Some(q) = rot {
            rotated_pages += 1;
            page_rotations.insert(chars.index, q);
        }
        let bitmap = match (rot, bitmap) {
            (Some(q), Some(b)) => {
                let quarters = (q / 90.0).round() as i32;
                let (w, h, buf) = rotate::rotate_bitmap_quarters(b.w, b.h, &b.buf, quarters);
                let (pw, ph) = if quarters.rem_euclid(2) == 1 {
                    (b.page_h_pt, b.page_w_pt)
                } else {
                    (b.page_w_pt, b.page_h_pt)
                };
                Some(pixels::PageBitmap {
                    w,
                    h,
                    buf,
                    page_w_pt: pw,
                    page_h_pt: ph,
                })
            }
            (_, b) => b,
        };
        let mut pl = layout::assemble(chars);
        pl.fusion = bitmap
            .as_ref()
            .map(|bmp| fusion::analyze_pixels(bmp, &pl))
            .map(|mut f| {
                f.garbage_ratio = trust;
                f
            })
            .or_else(|| {
                // No pixels (text-rich page) : still track glyph trust
                // for garbage detection (PUA glyph soup pages).
                Some(fusion::FusionData {
                    garbage_ratio: trust,
                    ..Default::default()
                })
            });
        for w in widgets {
            all_widgets.push((pl.index, w));
        }
        pages.push(pl);
    }) {
        Ok((r, _)) => (r, ()),
        Err(LoadError::Limit) => {
            return Err(PdfFailure::Corrupt(
                "document resource limit reached".into(),
            ));
        }
        Err(LoadError::Encrypted) => return Err(PdfFailure::Encrypted),
        Err(LoadError::NotPdf) => return Err(PdfFailure::NotPdf),
        Err(LoadError::Corrupt(code)) => {
            return Err(PdfFailure::Corrupt(format!(
                "corrupt document (pdfium error {code})"
            )));
        }
    };

    // ---- Tier B: OCR arbitration -----------------------------------------
    // Pages where the glyph stream failed any trust test get pixels→OCR.
    // Rec-space: CJK docs ride the universal recognizer; everyone else the
    // English one (digits/punct strongest there).
    let doc_cjk_hint = {
        let mut sample = String::new();
        for p in pages.iter().take(10) {
            for l in p.lines.iter().take(40) {
                sample.push_str(&l.text);
            }
        }
        let cjk = sample
            .chars()
            .filter(|c| {
                matches!(
                    crate::extract::language::char_script(*c),
                    crate::extract::language::Script::Han
                        | crate::extract::language::Script::Kana
                        | crate::extract::language::Script::Hangul
                )
            })
            .count();
        cjk * 10 > sample.chars().count()
    };
    // Rec-space arbitration: FONT NAMES are the honest script signal
    // (they survive broken ToUnicode maps; glyph codepoints don't).
    let font_names_l: String = raw
        .fonts
        .iter()
        .map(|f| f.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    let script_hint: &str = if [
        "mangal",
        "nirmala",
        "devanagari",
        "kohinoor",
        "aparajita",
        "gargi",
        "kalimati",
        "preeti",
        "kantipur",
    ]
    .iter()
    .any(|k| font_names_l.contains(k))
    {
        "deva"
    } else if doc_cjk_hint
        || [
            "simsun",
            "simhei",
            "kaiti",
            "ms gothic",
            "ms mincho",
            "meiryo",
            "malgun",
            "nanum",
            "gulim",
            "noto sans cjk",
            "wenquanyi",
            "uming",
            "ukai",
        ]
        .iter()
        .any(|k| font_names_l.contains(k))
    {
        "zh"
    } else {
        // Unknown script: the OCR confidence cascade decides live.
        "auto"
    };
    let mut needs_ocr: Vec<usize> = Vec::new();
    for p in &pages {
        let inkful = p
            .fusion
            .as_ref()
            .map(|f| f.has_visual_content && f.ink_ratio > 0.002)
            .unwrap_or(p.images > 0);
        let garbage = p
            .fusion
            .as_ref()
            .map(|f| f.garbage_ratio < 0.5)
            .unwrap_or(false);
        if (p.lines.is_empty() && inkful) || garbage {
            needs_ocr.push(p.index);
        }
    }
    let ocr_candidates = needs_ocr.len();
    let mut ocr_pages = 0usize;
    let mut ocr_conf_sum = 0f32;
    let mut ocr_conf_pages = 0usize;
    let mut ocr_failed = false;
    let mut decided_hint: Option<&'static str> = None;
    // Per-page OCR confidence for PageMeta (final-text trust).
    let mut ocr_page_conf: std::collections::HashMap<usize, f32> = std::collections::HashMap::new();
    if crate::config::cfg().debug.pdf {
        crate::diag!(
            "[ocr] candidates: {:?} (enabled={})",
            needs_ocr,
            ocr::enabled()
        );
    }
    if !needs_ocr.is_empty() && ocr::enabled() {
        needs_ocr.truncate(ocr::max_pages());
        // A 150 dpi render is up to 80 Mpx (320 MB of BGRA): nothing is
        // rendered unless OCR can run, and a page's pixels are dropped
        // before the next page renders. The PDFium lock is held while a
        // page renders, not while it is recognized.
        match ocr::ready(script_hint) {
            Ok(()) => {
                for pi in &needs_ocr {
                    let pixels = match engine::rasterize_page_at(bytes, *pi, 150.0) {
                        Ok(pixels) => pixels,
                        Err(LoadError::Limit) => {
                            return Err(PdfFailure::Corrupt("document pixel limit reached".into()));
                        }
                        Err(e) => {
                            if crate::config::cfg().debug.pdf {
                                crate::diag!("[ocr] rasterize failed: {e:?}");
                            }
                            break;
                        }
                    };
                    let Some(raw_bmp) = pixels else {
                        continue;
                    };
                    // Match Pass 1 orientation so OCR reads upright text and
                    // maps coordinates onto the canonicalized page frame.
                    let bmp = if let Some(&q) = page_rotations.get(pi) {
                        let quarters = (q / 90.0).round() as i32;
                        let (w, h, buf) = rotate::rotate_bitmap_quarters(
                            raw_bmp.w,
                            raw_bmp.h,
                            &raw_bmp.buf,
                            quarters,
                        );
                        let (pw, ph) = if quarters.rem_euclid(2) == 1 {
                            (raw_bmp.page_h_pt, raw_bmp.page_w_pt)
                        } else {
                            (raw_bmp.page_w_pt, raw_bmp.page_h_pt)
                        };
                        pixels::PageBitmap {
                            w,
                            h,
                            buf,
                            page_w_pt: pw,
                            page_h_pt: ph,
                        }
                    } else {
                        raw_bmp
                    };
                    // `pi` is a document page index, but `pages` holds only
                    // the pages that loaded: after a page PDFium could not
                    // load, a page's position is no longer its index.
                    let Ok(at) = pages.binary_search_by_key(pi, |p| p.index) else {
                        continue;
                    };
                    let t0 = std::time::Instant::now();
                    let hint = decided_hint.unwrap_or(script_hint);
                    match ocr::ocr_page(&bmp, hint) {
                        Ok((olines, kind)) if !olines.is_empty() => {
                            let (pw, ph) = (bmp.page_w_pt, bmp.page_h_pt);
                            let pc = ocr::lines_to_chars(&olines, *pi, pw, ph);
                            let mut pl = layout::assemble(pc);
                            // Tiny boxes and unmapped glyphs can leave no readable
                            // text. Keep the original layer and its partial status.
                            if pl.lines.is_empty() {
                                continue;
                            }
                            // First page of a cascaded doc locks the winner.
                            if decided_hint.is_none() {
                                decided_hint = Some(kind);
                                if crate::config::cfg().debug.pdf {
                                    crate::diag!("[ocr] recognizer locked: {kind}");
                                }
                            }
                            if crate::config::cfg().debug.pdf {
                                crate::diag!(
                                    "[ocr] page {pi}: {} lines in {:?}",
                                    olines.len(),
                                    t0.elapsed()
                                );
                            }
                            let conf = ocr::mean_confidence(&olines);
                            ocr_conf_sum += conf;
                            ocr_conf_pages += 1;
                            ocr_page_conf.insert(*pi, conf);
                            pl.fusion = pages[at].fusion.take();
                            if let Some(f) = pl.fusion.as_mut() {
                                f.garbage_ratio = 1.0;
                            }
                            pl.images = pages[at].images;
                            pages[at] = pl;
                            ocr_pages += 1;
                        }
                        Ok((_olines, _kind)) => {
                            if crate::config::cfg().debug.pdf {
                                crate::diag!(
                                    "[ocr] page {pi}: zero usable lines in {:?}",
                                    t0.elapsed()
                                );
                            }
                        }
                        Err(e) => {
                            ocr_failed = true;
                            if crate::config::cfg().debug.pdf {
                                crate::diag!("[ocr] page {pi} failed: {e}");
                            }
                            break;
                        }
                    }
                }
            }
            Err(e) => {
                ocr_failed = true;
                if crate::config::cfg().debug.pdf {
                    crate::diag!("[ocr] not run, no page rendered: {e}");
                }
            }
        }
    }

    let mut notes: Vec<String> = Vec::new();
    if raw.pages_read < raw.page_count && pages.len() < raw.pages_read {
        notes.push(format!(
            "document has {} pages; only the first {} were attempted (per-document page cap)",
            raw.page_count, raw.pages_read
        ));
    } else if raw.pages_read < raw.page_count {
        notes.push(format!(
            "document has {} pages; the first {} were read (per-document page cap)",
            raw.page_count, raw.pages_read
        ));
    }
    if ocr_pages > 0 {
        let mean = if ocr_conf_pages > 0 {
            ocr_conf_sum / ocr_conf_pages as f32
        } else {
            0.0
        };
        notes.push(format!(
            "{ocr_pages} page(s) were OCR'd (no usable text layer); mean recognition confidence {:.0}% : read numbers and proper nouns with care",
            mean * 100.0
        ));
    }
    if ocr_failed {
        notes.push(format!(
            "{} page(s) have no usable text layer and OCR was unavailable or failed",
            ocr_candidates - ocr_pages
        ));
    }
    if raw.oversized_pages > 0 {
        notes.push(format!(
            "{} PDF page(s) skipped because they exceeded the per-page character limit",
            raw.oversized_pages
        ));
    }
    let failed_pages = raw.pages_read - pages.len() - raw.oversized_pages;
    if failed_pages > 0 {
        notes.push(format!("{failed_pages} PDF page(s) failed to load"));
    }

    // ---- Tier A notes: scanned detection runs AFTER OCR arbitration. ----
    // A page that OCR recovered is NOT a dead scan anymore.
    let images: usize = pages.iter().map(|p| p.images).sum();
    let mut scanned_pages = 0usize;
    for p in &pages {
        let inkful = p
            .fusion
            .as_ref()
            .map(|f| f.has_visual_content && f.ink_ratio > 0.002)
            .unwrap_or(p.images > 0);
        if p.lines.is_empty() && inkful {
            scanned_pages += 1;
        }
    }
    if scanned_pages == raw.page_count && scanned_pages > 0 {
        notes.push(format!(
            "scanned/image-only PDF ({} pages): no text layer could be recovered; the pages could not be extracted",
            raw.page_count
        ));
    } else if scanned_pages > 0 {
        notes.push(format!(
            "{scanned_pages} of {} pages have no text layer and OCR did not recover them (content may be incomplete)",
            raw.page_count
        ));
    }
    if all_widgets.is_empty()
        && pages.iter().all(|p| p.lines.is_empty())
        && images == 0
        && raw.page_count > 0
    {
        notes.push("no extractable text found in this PDF".to_string());
    }
    if rotated_pages > 0 {
        notes.push(format!(
            "{rotated_pages} page(s) had vertical/rotated text and were frame-canonicalized (orientation handled transparently)"
        ));
    }
    let garbage_pages = pages
        .iter()
        .filter(|p| {
            p.fusion
                .as_ref()
                .map(|f| f.garbage_ratio < 0.6)
                .unwrap_or(false)
        })
        .count();
    if garbage_pages > 0 {
        notes.push(format!(
            "{garbage_pages} page(s) have broken font encodings (PUA glyph soup); text there is best-effort"
        ));
    }

    // Running heads / footers.
    reading::suppress_furniture(&mut pages);

    // Reading order per page. Vertical/rotated pages are an honest
    // flagged lane (best-effort; no column reconstruction in v1).
    let dbg = crate::config::cfg().debug.pdf;
    if dbg {
        crate::diag!("[parse] reading order start: {} pages", pages.len());
    }
    let mut vertical_pages = 0usize;
    let mut ordered_by_page: Vec<Vec<layout::Line>> = Vec::with_capacity(pages.len());
    for p in &pages {
        // Mixed-orientation remnant note: full-page verticality is already
        // canonicalized; what survives here is angled furniture in an
        // otherwise-horizontal page.
        if reading::is_vertical_suspect(p) {
            vertical_pages += 1;
        }
        if dbg {
            crate::diag!(
                "[parse] page {} ordering ({} lines)",
                p.index,
                p.lines.len()
            );
        }
        let mut ordered = match p.fusion.as_ref() {
            Some(f) if !f.regions.is_empty() => fusion::reading_order(p, f),
            _ => reading::page_order(p.lines.clone()),
        };
        if !p.columns.is_empty() {
            ordered = reading::columns_in_order(ordered, &p.columns);
        }
        // Splice form widgets at their visual position (they render as
        // list items : the markdown_line() already starts with "- ").
        let pw = p.height;
        for (wi, w) in all_widgets.iter().enumerate() {
            if w.0 != p.index {
                continue;
            }
            let _ = wi;
            let w = &w.1;
            let y0 = (pw - w.top).max(0.0);
            let line = layout::Line {
                text: w.markdown_line(),
                words: vec![layout::Word {
                    text: w.name.clone(),
                    x0: w.left,
                    x1: w.right,
                }],
                x0: w.left,
                y0,
                x1: w.right.max(w.left + 20.0),
                y1: y0 + 10.0,
                size: 10.0,
                weight: 400,
                italic: false,
                mono: false,
                font: 0,
                glyphs: 8,
                order: u32::MAX / 2,
                hyphen: None,
                page: p.index,
            };
            let pos = ordered
                .iter()
                .position(|l| l.y0 > y0)
                .unwrap_or(ordered.len());
            ordered.insert(pos, line);
        }
        ordered_by_page.push(ordered);
    }
    if vertical_pages > 0 {
        notes.push(format!(
            "{vertical_pages} of {} page(s) contain vertical or rotated text : vertical text extraction is best-effort and may be out of order",
            raw.page_count
        ));
    }

    layout::confirm_hyphens(&mut ordered_by_page);

    // Font context across the document.
    let all_lines: Vec<&layout::Line> = ordered_by_page.iter().flat_map(|v| v.iter()).collect();
    let ctx = blocks::font_ctx(&all_lines);

    // Semantic blocks.
    if dbg {
        crate::diag!("[parse] classify start");
    }
    let doc_blocks = blocks::classify(&pages, &ordered_by_page, &ctx);
    if dbg {
        crate::diag!("[parse] classify end: {} blocks", doc_blocks.len());
    }

    // Language sniff on the produced text.
    let mut sample = String::new();
    for l in all_lines.iter().take(400) {
        sample.push_str(&l.text);
        sample.push(' ');
        if sample.len() > 24_000 {
            break;
        }
    }
    let lang_info = crate::extract::language::detect_from_text(&sample);

    let meta = Meta {
        title: raw.meta.title.clone(),
        byline: raw.meta.author.clone(),
        published: pdf_date(&raw.meta.created).or(pdf_date(&raw.meta.modified)),
        site: None,
        description: raw.meta.subject.clone(),
        canonical: None,
    };

    // Per-page stats from the FINAL text state (post-OCR):
    // chars, ocr flag, and the trust of whichever engine
    // produced the text. Glyph pages without fusion data are
    // ordinary text pages : trust 1.0.
    let pages_meta = pages
        .iter()
        .map(|p| {
            let chars: usize = p.lines.iter().map(|l| l.text.chars().count()).sum();
            let ocr = ocr_page_conf.contains_key(&p.index);
            let confidence = if ocr {
                ocr_page_conf[&p.index]
            } else {
                p.fusion.as_ref().map(|f| f.garbage_ratio).unwrap_or(1.0)
            };
            PageMeta {
                page: p.index,
                chars,
                ocr,
                confidence: confidence.clamp(0.0, 1.0),
            }
        })
        .collect();

    Ok(ParsedPdf {
        blocks: doc_blocks,
        meta,
        outline: raw.outline,
        page_count: raw.page_count,
        pages_attempted: raw.pages_read,
        oversized_pages: raw.oversized_pages,
        unread_pages: ocr_candidates - ocr_pages,
        notes,
        lang: lang_info.code.clone(),
        lang_info,
        images,
        fonts: raw.fonts,
        pages_meta,
    })
}

#[cfg(test)]
mod tests;
