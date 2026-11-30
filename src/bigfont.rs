//! Big bitmap fonts for RSVP mode, rendered with Unicode quadrant block characters.
//!
//! Each terminal cell is split into a 2×2 grid of "sub-pixels" and drawn with one of the
//! 16 quadrant glyphs (`▘▝▀▖▌▞▛▗▚▐▜▄▙▟█`). On the Cardputer Zero a cell is about 7×15 px,
//! so a sub-pixel is roughly 3.5×7.5 px. Vertical resolution is the scarce resource: the
//! smallest legible lowercase needs 4 sub-pixel rows, which fixes how small "medium" can go.
//!
//! * [`LARGE`]: 9-row grid (caps rows 0–6, x-height rows 2–6, descenders 7–8, lowercase
//!   accents in row 0). 2-sub-pixel stems with 1-row horizontal strokes for even weight.
//! * [`MEDIUM`]: 7-row grid (caps rows 0–4, x-height rows 1–4, descenders 5–6), 1-sub-pixel
//!   stems, roughly two thirds the width. No accent row, so accents are dropped.
//!
//! Glyphs are proportional; [`GAP`] blank sub-pixel columns separate adjacent glyphs, which
//! also guarantees that no terminal cell contains pixels from two different glyphs (so a
//! single glyph, like the RSVP focus letter, can be colored independently).

use crate::config::RsvpFont;

/// Terminal rows RSVP needs besides the word itself: two guide rows and the status bar.
const RSVP_CHROME_ROWS: u16 = 3;

/// Font to use for `size` on a terminal `rows` tall: steps down Large → Medium → `None`
/// (normal text) when the screen is too short for the requested size.
pub fn for_size(size: RsvpFont, rows: u16) -> Option<&'static Font> {
    let candidates: &[&'static Font] = match size {
        RsvpFont::Small => &[],
        RsvpFont::Medium => &[&MEDIUM],
        RsvpFont::Large => &[&LARGE, &MEDIUM],
    };
    candidates
        .iter()
        .copied()
        .find(|f| rows >= f.cell_rows() + RSVP_CHROME_ROWS)
}

/// Blank sub-pixel columns between glyphs.
pub const GAP: usize = 1;

/// Number of condensing levels tried by [`Font::rasterize_fit`] after the regular width.
pub const MAX_CONDENSE: u8 = 2;

/// Minimum lit rows for a column to count as part of a vertical stem when condensing.
const STEM_MIN_ROWS: u32 = 4;

type GlyphTable = &'static [(char, &'static [&'static str])];

/// A bitmap font drawn with quadrant blocks.
#[derive(Debug)]
pub struct Font {
    /// Sub-pixel rows per glyph.
    rows: usize,
    /// Whether lowercase accents are drawn (needs a free row above the x-height).
    accents: bool,
    /// Widest glyph in `glyphs` (accents never widen a glyph).
    max_glyph_width: usize,
    glyphs: GlyphTable,
}

/// Large RSVP font: ~52 px capitals on the Cardputer Zero.
pub static LARGE: Font = Font {
    rows: 9,
    accents: true,
    max_glyph_width: 10,
    glyphs: LARGE_GLYPHS,
};

/// Medium RSVP font: ~37 px capitals, narrower and lighter than [`LARGE`].
pub static MEDIUM: Font = Font {
    rows: 7,
    accents: false,
    max_glyph_width: 6,
    glyphs: MEDIUM_GLYPHS,
};

/// A rasterized word: a column-major sub-pixel bitmap plus per-glyph column spans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raster {
    /// One entry per sub-pixel column; bit `r` set = row `r` lit.
    pub columns: Vec<u16>,
    /// `(start_column, width)` of each source character, in order.
    pub glyphs: Vec<(usize, usize)>,
}

impl Raster {
    pub fn width(&self) -> usize {
        self.columns.len()
    }

    /// Glyph index owning sub-pixel column `x`, if any.
    pub fn owner(&self, x: usize) -> Option<usize> {
        self.glyphs
            .iter()
            .position(|&(start, w)| x >= start && x < start + w)
    }

    pub fn lit(&self, x: usize, row: usize) -> bool {
        row < 16 && self.columns.get(x).is_some_and(|c| c & (1 << row) != 0)
    }
}

impl Font {
    /// Terminal rows occupied by one line of text in this font.
    pub fn cell_rows(&self) -> u16 {
        self.rows.div_ceil(2) as u16
    }

    /// Rasterize `word` at full width. Returns `None` if any character has no glyph.
    #[cfg(test)]
    pub fn rasterize(&self, word: &str) -> Option<Raster> {
        self.rasterize_condensed(word, 0)
    }

    /// Rasterize `word` at the widest condensing level whose result is at most `max_width`
    /// sub-pixel columns. Height never changes, so long words stay big, just narrower.
    pub fn rasterize_fit(&self, word: &str, max_width: usize) -> Option<Raster> {
        (0..=MAX_CONDENSE)
            .map_while(|level| self.rasterize_condensed(word, level))
            .find(|r| r.width() <= max_width)
    }

    /// Rasterize with glyphs narrowed by `level` (see [`condense`]).
    pub fn rasterize_condensed(&self, word: &str, level: u8) -> Option<Raster> {
        let mut columns = Vec::new();
        let mut glyphs = Vec::new();
        for (i, ch) in word.chars().enumerate() {
            let cols = condense(self.glyph_columns(ch)?, level);
            if i > 0 {
                columns.extend(std::iter::repeat_n(0u16, GAP));
            }
            glyphs.push((columns.len(), cols.len()));
            columns.extend(cols);
        }
        Some(Raster { columns, glyphs })
    }

    /// Split `word` into RSVP chunks that each fit in `max_width` sub-pixel columns at some
    /// condensing level. Words that already fit, or contain characters without glyphs
    /// (which are shown at normal size anyway), are returned whole.
    ///
    /// Splits first after dashes (`Brigadier-` `General`, `ourselves—` `that`), merging
    /// neighbouring pieces back together while they still fit; any piece that is still too
    /// wide is broken into hyphenated chunks (`Vondervotte-` `imittiss.`).
    ///
    /// This runs for every word of a book when RSVP starts, so the common cases (short
    /// words, words that fit at full width, unsupported characters) skip rasterizing.
    pub fn split_to_fit(&self, word: String, max_width: usize) -> Vec<String> {
        let n = word.chars().count();
        if n * (self.max_glyph_width + GAP) <= max_width + GAP {
            return vec![word];
        }
        match self.plain_width(&word) {
            Some(w) if w > max_width => {}
            _ => return vec![word],
        }
        let fits = |s: &str| self.rasterize_fit(s, max_width).is_some();
        if fits(&word) {
            return vec![word];
        }

        let mut pieces: Vec<String> = Vec::new();
        let mut cur = String::new();
        for ch in word.chars() {
            cur.push(ch);
            if matches!(ch, '-' | '–' | '—') && cur.chars().count() > 1 {
                pieces.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            pieces.push(cur);
        }

        let mut out: Vec<String> = Vec::new();
        for piece in pieces {
            if let Some(last) = out.last_mut() {
                let joined = format!("{last}{piece}");
                if fits(&joined) {
                    *last = joined;
                    continue;
                }
            }
            if fits(&piece) {
                out.push(piece);
            } else {
                out.extend(break_hyphenated(&piece, &fits));
            }
        }
        out
    }

    /// Uncondensed width of `word` without allocating, or `None` if a character is unsupported.
    fn plain_width(&self, word: &str) -> Option<usize> {
        let mut total = 0usize;
        for (i, ch) in word.chars().enumerate() {
            let ch = fold_typography(ch);
            let rows = self
                .lookup(ch)
                .or_else(|| decompose(ch).and_then(|(base, _)| self.lookup(base)))?;
            total += rows.first().map_or(0, |r| r.len()) + if i > 0 { GAP } else { 0 };
        }
        Some(total)
    }

    /// Columns for one character (handles typographic folding and accents).
    fn glyph_columns(&self, ch: char) -> Option<Vec<u16>> {
        let ch = fold_typography(ch);
        if let Some(rows) = self.lookup(ch) {
            return Some(to_columns(rows, None));
        }
        let (base, accent) = decompose(ch)?;
        if !self.accents {
            // No accent row: show the plain letter (with its dot, for the i family).
            let base = if base == 'ı' { 'i' } else { base };
            return self.lookup(base).map(|rows| to_columns(rows, None));
        }
        let rows = self.lookup(base)?;
        // Uppercase letters have no headroom for an accent row; render them plain.
        let accent = if base.is_lowercase() { accent } else { None };
        Some(to_columns(rows, accent))
    }

    fn lookup(&self, ch: char) -> Option<&'static [&'static str]> {
        self.glyphs
            .iter()
            .find(|(c, _)| *c == ch)
            .map(|(_, rows)| *rows)
    }
}

/// True for invisible formatting characters (BOM / zero-width joiners, variation selectors,
/// soft hyphens) that ebooks embed in words and that should never be displayed.
pub fn is_invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}' | '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}'
    )
}

/// Break a dash-free word into the longest `prefix-` chunks that fit, with the last chunk
/// unhyphenated. Always makes progress, even if a single glyph is wider than the screen.
fn break_hyphenated(word: &str, fits: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut rest: Vec<char> = word.chars().collect();
    let mut out = Vec::new();
    while !rest.is_empty() {
        let whole: String = rest.iter().collect();
        if rest.len() == 1 || fits(&whole) {
            out.push(whole);
            break;
        }
        let take = (1..rest.len())
            .rev()
            .find(|&n| fits(&format!("{}-", rest.iter().take(n).collect::<String>())))
            .unwrap_or(1);
        out.push(format!("{}-", rest.iter().take(take).collect::<String>()));
        rest.drain(..take);
    }
    out
}

/// Narrow a glyph without changing its height.
///
/// * Level 1 merges doubled stems: a column identical to its left neighbour with at least
///   [`STEM_MIN_ROWS`] lit rows is dropped (`##..##` → `#..#`). Round shapes keep their
///   curves because their edge columns differ.
/// * Level 2 additionally shortens horizontal runs: in any run of three or more identical
///   lit columns, one column is dropped (bars of `E`, `T`, `m`, `w`, `—` …).
fn condense(cols: Vec<u16>, level: u8) -> Vec<u16> {
    if level == 0 {
        return cols;
    }
    let mut out: Vec<u16> = Vec::with_capacity(cols.len());
    let mut run = 0usize;
    for c in cols {
        let same = out.last() == Some(&c) && c != 0;
        run = if same { run + 1 } else { 1 };
        let stem = same && c.count_ones() >= STEM_MIN_ROWS;
        let bar = level >= 2 && same && run == 3;
        if stem || bar {
            continue;
        }
        out.push(c);
    }
    out
}

/// Quadrant bit for the top-left sub-pixel of a cell.
pub const TL: u8 = 1;
/// Quadrant bit for the top-right sub-pixel of a cell.
pub const TR: u8 = 2;
/// Quadrant bit for the bottom-left sub-pixel of a cell.
pub const BL: u8 = 4;
/// Quadrant bit for the bottom-right sub-pixel of a cell.
pub const BR: u8 = 8;

/// Map a 4-bit mask of lit sub-pixels ([`TL`] | [`TR`] | [`BL`] | [`BR`]) to its quadrant character.
pub fn quadrant(mask: u8) -> char {
    const TABLE: [char; 16] = [
        ' ', '▘', '▝', '▀', '▖', '▌', '▞', '▛', '▗', '▚', '▐', '▜', '▄', '▙', '▟', '█',
    ];
    TABLE.get(usize::from(mask)).copied().unwrap_or(' ')
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Accent {
    Acute,
    Grave,
    Circumflex,
    Diaeresis,
    Tilde,
    Ring,
    Cedilla,
}

fn to_columns(rows: &[&str], accent: Option<Accent>) -> Vec<u16> {
    let width = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut cols = vec![0u16; width];
    for (r, row) in rows.iter().enumerate().take(16) {
        for (x, b) in row.bytes().enumerate() {
            if b == b'#' {
                if let Some(c) = cols.get_mut(x) {
                    *c |= 1 << r;
                }
            }
        }
    }
    if let Some(accent) = accent {
        apply_accent(&mut cols, accent);
    }
    cols
}

fn apply_accent(cols: &mut [u16], accent: Accent) {
    let w = cols.len();
    let mid = w / 2;
    let (row, xs): (usize, Vec<usize>) = match accent {
        Accent::Acute => (0, vec![mid, mid + 1]),
        Accent::Grave => (0, vec![mid.saturating_sub(2), mid.saturating_sub(1)]),
        Accent::Circumflex | Accent::Ring => (0, (mid.saturating_sub(2)..mid + 2).collect()),
        Accent::Diaeresis => (0, vec![0, 1, w.saturating_sub(2), w.saturating_sub(1)]),
        Accent::Tilde => (0, (0..w).filter(|&x| x != mid).collect()),
        Accent::Cedilla => (7, vec![mid.saturating_sub(1), mid]),
    };
    if row == 0 {
        // Replace whatever the base glyph had in the accent row (e.g. the dot of `i`).
        for c in cols.iter_mut() {
            *c &= !1;
        }
    }
    for x in xs {
        if let Some(c) = cols.get_mut(x) {
            *c |= 1 << row;
        }
    }
}

fn fold_typography(ch: char) -> char {
    match ch {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' | '\u{2032}' | '`' | '´' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' | '\u{2033}' | '«' | '»' => '"',
        '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2212}' => '-',
        '\u{2015}' => '—',
        '\u{00A0}' | '\u{2009}' | '\u{202F}' => ' ',
        '\u{2022}' | '\u{00B7}' => '·',
        _ => ch,
    }
}

fn decompose(ch: char) -> Option<(char, Option<Accent>)> {
    use Accent::{Acute, Cedilla, Circumflex, Diaeresis, Grave, Ring, Tilde};
    let (base, accent) = match ch {
        'à' => ('a', Grave),
        'á' => ('a', Acute),
        'â' => ('a', Circumflex),
        'ã' => ('a', Tilde),
        'ä' => ('a', Diaeresis),
        'å' => ('a', Ring),
        'ç' => ('c', Cedilla),
        'è' => ('e', Grave),
        'é' => ('e', Acute),
        'ê' => ('e', Circumflex),
        'ë' => ('e', Diaeresis),
        'ì' => ('ı', Grave),
        'í' => ('ı', Acute),
        'î' => ('ı', Circumflex),
        'ï' => ('ı', Diaeresis),
        'ñ' => ('n', Tilde),
        'ò' => ('o', Grave),
        'ó' => ('o', Acute),
        'ô' => ('o', Circumflex),
        'õ' => ('o', Tilde),
        'ö' => ('o', Diaeresis),
        'ù' => ('u', Grave),
        'ú' => ('u', Acute),
        'û' => ('u', Circumflex),
        'ü' => ('u', Diaeresis),
        'ý' => ('y', Acute),
        'ÿ' => ('y', Diaeresis),
        'À'..='Å' => ('A', Grave),
        'Ç' => ('C', Cedilla),
        'È'..='Ë' => ('E', Grave),
        'Ì'..='Ï' => ('I', Grave),
        'Ñ' => ('N', Tilde),
        'Ò'..='Ö' => ('O', Grave),
        'Ù'..='Ü' => ('U', Grave),
        'Ý' => ('Y', Acute),
        _ => return None,
    };
    Some((base, Some(accent)))
}

// Glyph tables. Rows run top to bottom starting at row 0; omitted trailing rows are blank.
// `#` = lit sub-pixel, `.` = unlit. Every row of a glyph must have the same length.

#[rustfmt::skip]
const LARGE_GLYPHS: GlyphTable = &[
    (' ', &["...."]),
    // ---- Uppercase -------------------------------------------------------------------
    ('A', &[".####.", "##..##", "##..##", "######", "##..##", "##..##", "##..##"]),
    ('B', &["#####.", "##..##", "##..##", "#####.", "##..##", "##..##", "#####."]),
    ('C', &[".####.", "##..##", "##....", "##....", "##....", "##..##", ".####."]),
    ('D', &["####..", "##.##.", "##..##", "##..##", "##..##", "##.##.", "####.."]),
    ('E', &["######", "##....", "##....", "#####.", "##....", "##....", "######"]),
    ('F', &["######", "##....", "##....", "#####.", "##....", "##....", "##...."]),
    ('G', &[".####.", "##..##", "##....", "##.###", "##..##", "##..##", ".#####"]),
    ('H', &["##..##", "##..##", "##..##", "######", "##..##", "##..##", "##..##"]),
    ('I', &["######", "..##..", "..##..", "..##..", "..##..", "..##..", "######"]),
    ('J', &["..####", "....##", "....##", "....##", "##..##", "##..##", ".####."]),
    ('K', &["##..##", "##.##.", "####..", "###...", "####..", "##.##.", "##..##"]),
    ('L', &["##....", "##....", "##....", "##....", "##....", "##....", "######"]),
    ('M', &["##...##", "###.###", "#######", "##.#.##", "##...##", "##...##", "##...##"]),
    ('N', &["##..##", "###.##", "###.##", "######", "##.###", "##.###", "##..##"]),
    ('O', &[".####.", "##..##", "##..##", "##..##", "##..##", "##..##", ".####."]),
    ('P', &["#####.", "##..##", "##..##", "#####.", "##....", "##....", "##...."]),
    ('Q', &[".####.", "##..##", "##..##", "##..##", "##..##", "##.##.", ".##.##"]),
    ('R', &["#####.", "##..##", "##..##", "#####.", "####..", "##.##.", "##..##"]),
    ('S', &[".####.", "##..##", "##....", ".####.", "....##", "##..##", ".####."]),
    ('T', &["######", "..##..", "..##..", "..##..", "..##..", "..##..", "..##.."]),
    ('U', &["##..##", "##..##", "##..##", "##..##", "##..##", "##..##", ".####."]),
    ('V', &["##..##", "##..##", "##..##", "##..##", "##..##", ".####.", "..##.."]),
    ('W', &["##...##", "##...##", "##...##", "##.#.##", "#######", "###.###", "##...##"]),
    ('X', &["##..##", "##..##", ".####.", "..##..", ".####.", "##..##", "##..##"]),
    ('Y', &["##..##", "##..##", "##..##", ".####.", "..##..", "..##..", "..##.."]),
    ('Z', &["######", "....##", "...##.", "..##..", ".##...", "##....", "######"]),
    // ---- Lowercase -------------------------------------------------------------------
    ('a', &["......", "......", ".####.", "....##", ".#####", "##..##", ".#####"]),
    ('b', &["##....", "##....", "#####.", "##..##", "##..##", "##..##", "#####."]),
    ('c', &["......", "......", ".####.", "##....", "##....", "##....", ".####."]),
    ('d', &["....##", "....##", ".#####", "##..##", "##..##", "##..##", ".#####"]),
    ('e', &["......", "......", ".####.", "##..##", "######", "##....", ".####."]),
    ('f', &["..###", ".##..", "#####", ".##..", ".##..", ".##..", ".##.."]),
    ('g', &["......", "......", ".#####", "##..##", "##..##", "##..##", ".#####", "....##", ".####."]),
    ('h', &["##....", "##....", "#####.", "##..##", "##..##", "##..##", "##..##"]),
    ('i', &["##", "..", "##", "##", "##", "##", "##"]),
    ('ı', &["....", "....", ".##.", ".##.", ".##.", ".##.", ".##."]),
    ('j', &["..##", "....", "..##", "..##", "..##", "..##", "..##", "..##", "###."]),
    ('k', &["##....", "##....", "##..##", "##.##.", "####..", "##.##.", "##..##"]),
    ('l', &["##.", "##.", "##.", "##.", "##.", "##.", ".##"]),
    ('m', &["........", "........", "#######.", "##.##.##", "##.##.##", "##.##.##", "##.##.##"]),
    ('n', &["......", "......", "#####.", "##..##", "##..##", "##..##", "##..##"]),
    ('o', &["......", "......", ".####.", "##..##", "##..##", "##..##", ".####."]),
    ('p', &["......", "......", "#####.", "##..##", "##..##", "##..##", "#####.", "##....", "##...."]),
    ('q', &["......", "......", ".#####", "##..##", "##..##", "##..##", ".#####", "....##", "....##"]),
    ('r', &["......", "......", "##.###", "###...", "##....", "##....", "##...."]),
    ('s', &["......", "......", ".#####", "##....", ".####.", "....##", "#####."]),
    ('t', &[".##..", ".##..", "#####", ".##..", ".##..", ".##..", "..###"]),
    ('u', &["......", "......", "##..##", "##..##", "##..##", "##..##", ".#####"]),
    ('v', &["......", "......", "##..##", "##..##", "##..##", ".####.", "..##.."]),
    ('w', &["........", "........", "##....##", "##.##.##", "##.##.##", "##.##.##", ".##..##."]),
    ('x', &["......", "......", "##..##", ".####.", "..##..", ".####.", "##..##"]),
    ('y', &["......", "......", "##..##", "##..##", "##..##", "##..##", ".#####", "....##", ".####."]),
    ('z', &["......", "......", "######", "...##.", "..##..", ".##...", "######"]),
    // ---- Digits ----------------------------------------------------------------------
    ('0', &[".####.", "##..##", "##.###", "######", "###.##", "##..##", ".####."]),
    ('1', &["..##..", ".###..", "..##..", "..##..", "..##..", "..##..", ".####."]),
    ('2', &[".####.", "##..##", "....##", "...##.", "..##..", ".##...", "######"]),
    ('3', &[".####.", "##..##", "....##", "..###.", "....##", "##..##", ".####."]),
    ('4', &["...###", "..####", ".##.##", "##..##", "######", "....##", "....##"]),
    ('5', &["######", "##....", "#####.", "....##", "....##", "##..##", ".####."]),
    ('6', &["..###.", ".##...", "##....", "#####.", "##..##", "##..##", ".####."]),
    ('7', &["######", "....##", "...##.", "..##..", "..##..", "..##..", "..##.."]),
    ('8', &[".####.", "##..##", "##..##", ".####.", "##..##", "##..##", ".####."]),
    ('9', &[".####.", "##..##", "##..##", ".#####", "....##", "...##.", ".###.."]),
    // ---- Punctuation -----------------------------------------------------------------
    ('.', &["..", "..", "..", "..", "..", "..", "##"]),
    (',', &["..", "..", "..", "..", "..", "..", "##", ".#"]),
    (':', &["..", "..", "..", "##", "..", "..", "##"]),
    (';', &["..", "..", "..", "##", "..", "..", "##", ".#"]),
    ('!', &["##", "##", "##", "##", "##", "..", "##"]),
    ('?', &[".####.", "##..##", "....##", "...##.", "..##..", "......", "..##.."]),
    ('\'', &["##", "##"]),
    ('"', &["##.##", "##.##"]),
    ('-', &["....", "....", "....", "....", "####"]),
    ('–', &["......", "......", "......", "......", "######"]),
    ('—', &["..........", "..........", "..........", "..........", "##########"]),
    ('…', &["........", "........", "........", "........", "........", "........", "##.##.##"]),
    ('·', &["..", "..", "..", "..", "##"]),
    ('(', &[".##", "##.", "##.", "##.", "##.", "##.", "##.", ".##"]),
    (')', &["##.", ".##", ".##", ".##", ".##", ".##", ".##", "##."]),
    ('[', &["###", "##.", "##.", "##.", "##.", "##.", "##.", "###"]),
    (']', &["###", ".##", ".##", ".##", ".##", ".##", ".##", "###"]),
    ('/', &["....##", "....##", "...##.", "..##..", ".##...", "##....", "##...."]),
    ('*', &["......", "##..##", ".####.", "######", ".####.", "##..##"]),
    ('+', &["......", "......", "..##..", "..##..", "######", "..##..", "..##.."]),
    ('=', &["......", "......", "......", "######", "......", "######"]),
    ('_', &["......", "......", "......", "......", "......", "......", "......", "######"]),
    ('&', &[".###..", "##.##.", "##.##.", ".###..", "##.###", "##.##.", ".##.##"]),
    ('%', &["##...#", "##..##", "...##.", "..##..", ".##...", "##..##", "#...##"]),
    ('#', &[".##.##", ".##.##", "######", ".##.##", "######", ".##.##", ".##.##"]),
    ('$', &["..##..", ".#####", "##....", ".####.", "....##", "#####.", "..##.."]),
    ('@', &[".####.", "##..##", "##.###", "##.###", "##.##.", "##....", ".####."]),
];

#[rustfmt::skip]
const MEDIUM_GLYPHS: GlyphTable = &[
    (' ', &["..."]),
    // ---- Uppercase -------------------------------------------------------------------
    ('A', &[".##.", "#..#", "####", "#..#", "#..#"]),
    ('B', &["###.", "#..#", "###.", "#..#", "###."]),
    ('C', &[".###", "#...", "#...", "#...", ".###"]),
    ('D', &["###.", "#..#", "#..#", "#..#", "###."]),
    ('E', &["####", "#...", "###.", "#...", "####"]),
    ('F', &["####", "#...", "###.", "#...", "#..."]),
    ('G', &[".###", "#...", "#.##", "#..#", ".###"]),
    ('H', &["#..#", "#..#", "####", "#..#", "#..#"]),
    ('I', &["###", ".#.", ".#.", ".#.", "###"]),
    ('J', &["..##", "...#", "...#", "#..#", ".##."]),
    ('K', &["#..#", "#.#.", "##..", "#.#.", "#..#"]),
    ('L', &["#...", "#...", "#...", "#...", "####"]),
    ('M', &["#...#", "##.##", "#.#.#", "#...#", "#...#"]),
    ('N', &["#..#", "##.#", "#.##", "#..#", "#..#"]),
    ('O', &[".##.", "#..#", "#..#", "#..#", ".##."]),
    ('P', &["###.", "#..#", "###.", "#...", "#..."]),
    ('Q', &[".##.", "#..#", "#..#", "#.#.", ".#.#"]),
    ('R', &["###.", "#..#", "###.", "#.#.", "#..#"]),
    ('S', &[".###", "#...", ".##.", "...#", "###."]),
    ('T', &["###", ".#.", ".#.", ".#.", ".#."]),
    ('U', &["#..#", "#..#", "#..#", "#..#", ".##."]),
    ('V', &["#...#", "#...#", ".#.#.", ".#.#.", "..#.."]),
    ('W', &["#...#", "#...#", "#.#.#", "##.##", "#...#"]),
    ('X', &["#..#", "#..#", ".##.", "#..#", "#..#"]),
    ('Y', &["#.#", "#.#", ".#.", ".#.", ".#."]),
    ('Z', &["####", "..#.", ".#..", "#...", "####"]),
    // ---- Lowercase -------------------------------------------------------------------
    ('a', &["....", ".###", "#..#", "#..#", ".###"]),
    ('b', &["#...", "###.", "#..#", "#..#", "###."]),
    ('c', &["....", ".###", "#...", "#...", ".###"]),
    ('d', &["...#", ".###", "#..#", "#..#", ".###"]),
    ('e', &["....", ".##.", "####", "#...", ".###"]),
    ('f', &["..##", ".#..", "###.", ".#..", ".#.."]),
    ('g', &["....", ".###", "#..#", "#..#", ".###", "...#", ".##."]),
    ('h', &["#...", "###.", "#..#", "#..#", "#..#"]),
    ('i', &["#", ".", "#", "#", "#"]),
    ('ı', &[".", "#", "#", "#", "#"]),
    ('j', &["..#", "...", "..#", "..#", "..#", "..#", "##."]),
    ('k', &["#...", "#.#.", "##..", "#.#.", "#..#"]),
    ('l', &["#.", "#.", "#.", "#.", ".#"]),
    ('m', &[".....", "####.", "#.#.#", "#.#.#", "#.#.#"]),
    ('n', &["....", "###.", "#..#", "#..#", "#..#"]),
    ('o', &["....", ".##.", "#..#", "#..#", ".##."]),
    ('p', &["....", "###.", "#..#", "#..#", "###.", "#...", "#..."]),
    ('q', &["....", ".###", "#..#", "#..#", ".###", "...#", "...#"]),
    ('r', &["....", "#.##", "##..", "#...", "#..."]),
    ('s', &["....", ".###", "##..", "..##", "###."]),
    ('t', &[".#..", "###.", ".#..", ".#..", "..##"]),
    ('u', &["....", "#..#", "#..#", "#..#", ".###"]),
    ('v', &[".....", "#...#", "#...#", ".#.#.", "..#.."]),
    ('w', &[".....", "#...#", "#.#.#", "#.#.#", ".#.#."]),
    ('x', &["....", "#..#", ".##.", ".##.", "#..#"]),
    ('y', &["....", "#..#", "#..#", "#..#", ".###", "...#", ".##."]),
    ('z', &["....", "####", "..#.", ".#..", "####"]),
    // ---- Digits ----------------------------------------------------------------------
    ('0', &[".##.", "#.##", "##.#", "#..#", ".##."]),
    ('1', &[".#.", "##.", ".#.", ".#.", "###"]),
    ('2', &["###.", "...#", ".##.", "#...", "####"]),
    ('3', &["###.", "...#", ".##.", "...#", "###."]),
    ('4', &["#..#", "#..#", "####", "...#", "...#"]),
    ('5', &["####", "#...", "###.", "...#", "###."]),
    ('6', &[".##.", "#...", "###.", "#..#", ".##."]),
    ('7', &["####", "...#", "..#.", ".#..", ".#.."]),
    ('8', &[".##.", "#..#", ".##.", "#..#", ".##."]),
    ('9', &[".##.", "#..#", ".###", "...#", ".##."]),
    // ---- Punctuation -----------------------------------------------------------------
    ('.', &[".", ".", ".", ".", "#"]),
    (',', &[".", ".", ".", ".", "#", "#"]),
    (':', &[".", ".", "#", ".", "#"]),
    (';', &[".", ".", "#", ".", "#", "#"]),
    ('!', &["#", "#", "#", ".", "#"]),
    ('?', &["###.", "...#", ".##.", "....", ".#.."]),
    ('\'', &["#", "#"]),
    ('"', &["#.#", "#.#"]),
    ('-', &["...", "...", "###"]),
    ('–', &["....", "....", "####"]),
    ('—', &["......", "......", "######"]),
    ('…', &[".....", ".....", ".....", ".....", "#.#.#"]),
    ('·', &[".", ".", "#"]),
    ('(', &[".#", "#.", "#.", "#.", "#.", ".#"]),
    (')', &["#.", ".#", ".#", ".#", ".#", "#."]),
    ('[', &["##", "#.", "#.", "#.", "#.", "##"]),
    (']', &["##", ".#", ".#", ".#", ".#", "##"]),
    ('/', &["...#", "..#.", ".#..", ".#..", "#..."]),
    ('*', &["...", "#.#", ".#.", "#.#"]),
    ('+', &["...", ".#.", "###", ".#."]),
    ('=', &["...", "###", "...", "###"]),
    ('_', &["...", "...", "...", "...", "...", "###"]),
    ('&', &[".#..", "#.#.", ".#..", "#.##", ".##."]),
    ('%', &["#..#", "..#.", ".#..", "#...", "#..#"]),
    ('#', &[".#.#", "####", ".#.#", "####", ".#.#"]),
    ('$', &[".###", "##..", ".##.", "..##", "###."]),
    ('@', &[".##.", "#..#", "#.##", "#...", ".###"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    const FONTS: [&Font; 2] = [&LARGE, &MEDIUM];

    /// Render a raster as ASCII art (for assertions and eyeballing with `--nocapture`).
    fn ascii(font: &Font, r: &Raster) -> Vec<String> {
        (0..font.rows)
            .map(|row| {
                (0..r.width())
                    .map(|x| if r.lit(x, row) { '#' } else { '.' })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn glyph_tables_are_well_formed_and_cover_the_same_characters() {
        for font in FONTS {
            let mut seen = std::collections::HashSet::new();
            for (ch, rows) in font.glyphs {
                assert!(seen.insert(*ch), "duplicate glyph {ch:?}");
                assert!(!rows.is_empty() && rows.len() <= font.rows, "bad row count for {ch:?}");
                let w = rows.first().map_or(0, |r| r.len());
                assert!(w > 0 && w <= font.max_glyph_width, "bad width for glyph {ch:?}");
                for row in *rows {
                    assert_eq!(row.len(), w, "ragged row in {ch:?}");
                    assert!(row.bytes().all(|b| b == b'#' || b == b'.'), "bad byte in {ch:?}");
                }
            }
            for ch in ('a'..='z').chain('A'..='Z').chain('0'..='9') {
                assert!(font.lookup(ch).is_some(), "missing {ch:?}");
            }
        }
        let large: Vec<char> = LARGE.glyphs.iter().map(|(c, _)| *c).collect();
        let medium: Vec<char> = MEDIUM.glyphs.iter().map(|(c, _)| *c).collect();
        assert_eq!(large, medium);
        assert_eq!((LARGE.cell_rows(), MEDIUM.cell_rows()), (5, 4));
    }

    #[test]
    fn medium_is_narrower_than_large() {
        for word in ["reading", "Metempsychosis.", "THE", "minimum"] {
            let l = LARGE.rasterize(word).map(|r| r.width());
            let m = MEDIUM.rasterize(word).map(|r| r.width());
            assert!(m < l, "{word}: medium {m:?} vs large {l:?}");
        }
    }

    #[test]
    fn rasterize_spacing_and_ownership() {
        let r = LARGE.rasterize("Hi").unwrap_or_else(|| Raster { columns: vec![], glyphs: vec![] });
        assert_eq!(r.glyphs, vec![(0, 6), (7, 2)]);
        assert_eq!(r.width(), 9);
        assert_eq!(r.owner(6), None);
        assert_eq!(r.owner(7), Some(1));
        assert!(r.lit(0, 0) && !r.lit(6, 3) && r.lit(7, 0));
        let m = MEDIUM.rasterize("Hi").map(|r| r.glyphs);
        assert_eq!(m, Some(vec![(0, 4), (5, 1)]));
    }

    #[test]
    fn unsupported_characters_reject_whole_word() {
        for font in FONTS {
            assert!(font.rasterize("日本").is_none());
            assert!(font.rasterize("straße").is_none());
            assert!(font.rasterize("").is_some_and(|r| r.width() == 0));
        }
    }

    #[test]
    fn typography_and_accents_fold() {
        for font in FONTS {
            assert_eq!(font.rasterize("don\u{2019}t"), font.rasterize("don't"));
            assert_eq!(font.rasterize("\u{201C}a\u{201D}"), font.rasterize("\"a\""));
            assert!(font.rasterize("être").is_some() && font.rasterize("Bruyère").is_some());
            let cap = font.rasterize("É").map(|r| ascii(font, &r));
            assert_eq!(cap, font.rasterize("E").map(|r| ascii(font, &r)));
        }
        // Large draws lowercase accents in row 0 and leaves the body untouched.
        let plain = LARGE.rasterize("e").map(|r| ascii(&LARGE, &r));
        let acute = LARGE.rasterize("é").map(|r| ascii(&LARGE, &r));
        assert_ne!(plain, acute);
        assert_eq!(acute.as_ref().and_then(|a| a.first()).map(String::as_str), Some("...##."));
        assert_eq!(
            plain.as_ref().and_then(|a| a.get(2..)),
            acute.as_ref().and_then(|a| a.get(2..))
        );
        // The i family uses the dotless body plus the accent.
        let i_acute = LARGE.rasterize("í").map(|r| ascii(&LARGE, &r));
        assert_eq!(i_acute.as_ref().and_then(|a| a.first()).map(String::as_str), Some("..##"));
        let garcon = LARGE.rasterize("garçon");
        let cedilla_x = garcon.as_ref().and_then(|r| r.glyphs.get(3)).map(|g| g.0 + 2);
        assert!(garcon.is_some_and(|r| cedilla_x.is_some_and(|x| r.lit(x, 7))));
        // Medium has no accent row: accented letters render as their base letter.
        assert_eq!(MEDIUM.rasterize("é"), MEDIUM.rasterize("e"));
        assert_eq!(MEDIUM.rasterize("ï"), MEDIUM.rasterize("i"));
        assert_eq!(MEDIUM.rasterize("ç"), MEDIUM.rasterize("c"));
    }

    #[test]
    fn condensing_narrows_without_changing_height() {
        for word in ["Metempsychosis.", "HELLO", "mummy", "—"] {
            let widths: Vec<usize> = (0..=MAX_CONDENSE)
                .filter_map(|l| LARGE.rasterize_condensed(word, l).map(|r| r.width()))
                .collect();
            assert!(widths.windows(2).all(|p| p.get(1) <= p.first()), "{word}: {widths:?}");
            assert!(widths.last() < widths.first(), "{word} never narrowed: {widths:?}");
        }
        // Doubled stems merge: H `##..##` → `#..#`.
        let h = LARGE.rasterize_condensed("H", 1).map(|r| ascii(&LARGE, &r));
        assert_eq!(h.as_ref().and_then(|a| a.first()).map(String::as_str), Some("#..#"));
        // Glyph spans stay aligned with characters, so focus coloring still works.
        assert_eq!(LARGE.rasterize_condensed("mummy", 2).map(|r| r.glyphs.len()), Some(5));
    }

    #[test]
    fn rasterize_fit_picks_widest_level_that_fits() {
        let full = LARGE.rasterize("Metempsychosis.").map_or(0, |r| r.width());
        assert!(full > 90);
        let fitted = LARGE.rasterize_fit("Metempsychosis.", 90);
        assert!(fitted.as_ref().is_some_and(|r| r.width() <= 90));
        assert_eq!(LARGE.rasterize_fit("the", 90), LARGE.rasterize("the"));
        assert!(LARGE.rasterize_fit("Vondervotteimittiss.", 90).is_none());
        // Medium fits it uncondensed.
        assert_eq!(
            MEDIUM.rasterize_fit("Metempsychosis.", 90),
            MEDIUM.rasterize("Metempsychosis.")
        );
    }

    #[test]
    fn invisible_characters() {
        assert!(is_invisible('\u{FEFF}') && is_invisible('\u{200B}') && is_invisible('\u{FE0E}'));
        assert!(is_invisible('\u{00AD}') && !is_invisible('-') && !is_invisible('a'));
    }

    #[test]
    fn split_to_fit_prefers_dashes_then_hyphenates() {
        let fit = |s: &str| LARGE.rasterize_fit(s, 90).is_some();
        let split = |w: &str, max| LARGE.split_to_fit(w.to_string(), max);
        assert_eq!(split("the", 90), vec!["the"]);
        assert_eq!(split("Metempsychosis.", 90), vec!["Metempsychosis."]);
        assert_eq!(split("日本語", 4), vec!["日本語"]);

        let parts = split("ourselves—that—is—incomprehensible", 90);
        assert_eq!(parts.concat(), "ourselves—that—is—incomprehensible");
        assert!(parts.len() >= 2 && parts.iter().all(|p| fit(p)), "{parts:?}");
        assert!(parts.first().is_some_and(|p| p.ends_with('—')));

        let parts = split("Vondervotteimittiss.", 90);
        assert!(parts.len() == 2 && parts.iter().all(|p| fit(p)), "{parts:?}");
        assert!(parts.first().is_some_and(|p| p.ends_with('-')));
        assert_eq!(parts.concat().replacen('-', "", 1), "Vondervotteimittiss.");

        // Medium is narrower, so the same word needs no split.
        assert_eq!(
            MEDIUM.split_to_fit("Vondervotteimittiss.".to_string(), 90),
            vec!["Vondervotteimittiss."]
        );

        // Degenerate width still terminates with one glyph (+ hyphen) per chunk.
        assert_eq!(split("abc", 1), vec!["a-", "b-", "c"]);
    }

    #[test]
    fn for_size_steps_down_on_short_screens() {
        let pick = |s, rows| for_size(s, rows).map(|f| f.rows);
        assert_eq!(pick(RsvpFont::Large, 10), Some(9));
        assert_eq!(pick(RsvpFont::Large, 7), Some(7));
        assert_eq!(pick(RsvpFont::Large, 6), None);
        assert_eq!(pick(RsvpFont::Medium, 10), Some(7));
        assert_eq!(pick(RsvpFont::Medium, 6), None);
        assert_eq!(pick(RsvpFont::Small, 40), None);
    }

    #[test]
    fn quadrant_mapping() {
        assert_eq!(quadrant(0), ' ');
        assert_eq!(quadrant(TL | TR | BL | BR), '█');
        assert_eq!(quadrant(TL | TR), '▀');
        assert_eq!(quadrant(BL | BR), '▄');
        assert_eq!(quadrant(TL | BL), '▌');
        assert_eq!(quadrant(TR | BR), '▐');
        assert_eq!(quadrant(TL | BR), '▚');
        assert_eq!(quadrant(TR | BL), '▞');
        assert_eq!(quadrant(16), ' ');
    }

    /// `cargo test bigfont::tests::preview -- --nocapture --ignored` prints every glyph.
    #[test]
    #[ignore = "visual preview only"]
    fn preview() {
        for (name, font) in [("large", &LARGE), ("medium", &MEDIUM)] {
            println!("==== {name}");
            let all: String = font.glyphs.iter().map(|(c, _)| *c).collect();
            for chunk in all.chars().collect::<Vec<_>>().chunks(12) {
                let s: String = chunk.iter().collect();
                if let Some(r) = font.rasterize(&s) {
                    for line in ascii(font, &r) {
                        println!("{}", line.replace('.', " "));
                    }
                }
            }
        }
    }
}
