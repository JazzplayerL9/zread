//! Large bitmap font for RSVP mode, rendered with Unicode quadrant block characters.
//!
//! Each terminal cell is split into a 2×2 grid of "sub-pixels" and drawn with one of the
//! 16 quadrant glyphs (`▘▝▀▖▌▞▛▗▚▐▜▄▙▟█`). On the Cardputer Zero a cell is about 7×15 px,
//! so a sub-pixel is roughly 3.5×7.5 px. The glyphs therefore use 2-sub-pixel-wide vertical
//! stems and 1-sub-pixel-tall horizontal strokes, which gives visually even stroke weight.
//!
//! Glyph grid: [`ROWS`] sub-pixel rows. Rows 0–6 hold capitals / ascenders, rows 2–6 the
//! x-height, rows 7–8 descenders. Row 0 doubles as the accent row for lowercase letters.
//! Glyphs are proportional; [`GAP`] blank sub-pixel columns separate adjacent glyphs, which
//! also guarantees that no terminal cell contains pixels from two different glyphs (so a
//! single glyph, like the RSVP focus letter, can be colored independently).

/// Sub-pixel rows per glyph (rendered into `ceil(ROWS / 2)` terminal rows).
pub const ROWS: usize = 9;
/// Terminal rows occupied by one line of big text.
pub const CELL_ROWS: u16 = ROWS.div_ceil(2) as u16;
/// Blank sub-pixel columns between glyphs.
pub const GAP: usize = 1;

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
        row < ROWS && self.columns.get(x).is_some_and(|c| c & (1 << row) != 0)
    }
}

/// Number of condensing levels tried by [`rasterize_fit`] after the regular width.
pub const MAX_CONDENSE: u8 = 2;

/// Rasterize `word`. Returns `None` if any character has no big glyph.
#[cfg(test)]
pub fn rasterize(word: &str) -> Option<Raster> {
    rasterize_condensed(word, 0)
}

/// Rasterize `word` at the widest condensing level whose result is at most `max_width`
/// sub-pixel columns. Height never changes, so long words stay big, just narrower.
pub fn rasterize_fit(word: &str, max_width: usize) -> Option<Raster> {
    (0..=MAX_CONDENSE)
        .map_while(|level| rasterize_condensed(word, level))
        .find(|r| r.width() <= max_width)
}

/// True for invisible formatting characters (BOM / zero-width joiners, variation selectors,
/// soft hyphens) that ebooks embed in words and that should never be displayed.
pub fn is_invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}' | '\u{200B}'..='\u{200F}' | '\u{2060}'..='\u{2064}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}'
    )
}

/// Split `word` into RSVP chunks that each fit in `max_width` sub-pixel columns at some
/// condensing level. Words that already fit, or contain characters without big glyphs
/// (which are shown at normal size anyway), are returned whole.
///
/// Splits first after dashes (`Brigadier-` `General`, `ourselves—` `that`), merging
/// neighbouring pieces back together while they still fit; any piece that is still too
/// wide is broken into hyphenated chunks (`Vondervotte-` `imittiss.`).
///
/// This runs for every word of a book when RSVP starts, so the common cases (short words,
/// words that fit at full width, unsupported characters) are answered without rasterizing.
pub fn split_to_fit(word: String, max_width: usize) -> Vec<String> {
    let n = word.chars().count();
    if n * (MAX_GLYPH_WIDTH + GAP) <= max_width + GAP {
        return vec![word];
    }
    match plain_width(&word) {
        Some(w) if w > max_width => {}
        _ => return vec![word],
    }
    let fits = |s: &str| rasterize_fit(s, max_width).is_some();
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

/// Widest glyph in [`GLYPHS`] (accents never widen a glyph).
const MAX_GLYPH_WIDTH: usize = 10;

/// Uncondensed width of `word` without allocating, or `None` if a character is unsupported.
fn plain_width(word: &str) -> Option<usize> {
    let mut total = 0usize;
    for (i, ch) in word.chars().enumerate() {
        let ch = fold_typography(ch);
        let rows = lookup(ch).or_else(|| decompose(ch).and_then(|(base, _)| lookup(base)))?;
        total += rows.first().map_or(0, |r| r.len()) + if i > 0 { GAP } else { 0 };
    }
    Some(total)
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

/// Rasterize with glyphs narrowed by `level` (see [`condense`]).
pub fn rasterize_condensed(word: &str, level: u8) -> Option<Raster> {
    let mut columns = Vec::new();
    let mut glyphs = Vec::new();
    for (i, ch) in word.chars().enumerate() {
        let cols = condense(glyph_columns(ch)?, level);
        if i > 0 {
            columns.extend(std::iter::repeat_n(0u16, GAP));
        }
        glyphs.push((columns.len(), cols.len()));
        columns.extend(cols);
    }
    Some(Raster { columns, glyphs })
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

/// Minimum lit rows for a column to count as part of a vertical stem when condensing.
const STEM_MIN_ROWS: u32 = 4;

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

/// Columns for one character (handles typographic folding and accents).
fn glyph_columns(ch: char) -> Option<Vec<u16>> {
    let ch = fold_typography(ch);
    if let Some(rows) = lookup(ch) {
        return Some(to_columns(rows, None));
    }
    let (base, accent) = decompose(ch)?;
    let rows = lookup(base)?;
    // Uppercase letters have no headroom for an accent row; render them plain.
    let accent = if base.is_ascii_lowercase() { accent } else { None };
    Some(to_columns(rows, accent))
}

fn to_columns(rows: &[&str], accent: Option<Accent>) -> Vec<u16> {
    let width = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let mut cols = vec![0u16; width];
    for (r, row) in rows.iter().enumerate().take(ROWS) {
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

fn lookup(ch: char) -> Option<&'static [&'static str]> {
    GLYPHS
        .iter()
        .find(|(c, _)| *c == ch)
        .map(|(_, rows)| *rows)
}

/// Glyph table. Rows run top to bottom starting at row 0; omitted trailing rows are blank.
/// `#` = lit sub-pixel, `.` = unlit. Every row of a glyph must have the same length.
#[rustfmt::skip]
const GLYPHS: &[(char, &[&str])] = &[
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Render a raster as ASCII art (for assertions and eyeballing with `--nocapture`).
    fn ascii(r: &Raster) -> Vec<String> {
        (0..ROWS)
            .map(|row| {
                (0..r.width())
                    .map(|x| if r.lit(x, row) { '#' } else { '.' })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn glyph_table_is_well_formed() {
        let mut seen = std::collections::HashSet::new();
        for (ch, rows) in GLYPHS {
            assert!(seen.insert(*ch), "duplicate glyph {ch:?}");
            assert!(!rows.is_empty() && rows.len() <= ROWS, "bad row count for {ch:?}");
            let w = rows.first().map_or(0, |r| r.len());
            assert!(w > 0 && w <= MAX_GLYPH_WIDTH, "bad width for glyph {ch:?}");
            for row in *rows {
                assert_eq!(row.len(), w, "ragged row in {ch:?}");
                assert!(row.bytes().all(|b| b == b'#' || b == b'.'), "bad byte in {ch:?}");
            }
        }
        for ch in ('a'..='z').chain('A'..='Z').chain('0'..='9') {
            assert!(lookup(ch).is_some(), "missing {ch:?}");
        }
    }

    #[test]
    fn rasterize_spacing_and_ownership() {
        let r = rasterize("Hi").unwrap_or_else(|| Raster { columns: vec![], glyphs: vec![] });
        assert_eq!(r.glyphs, vec![(0, 6), (7, 2)]);
        assert_eq!(r.width(), 9);
        assert_eq!(r.owner(6), None);
        assert_eq!(r.owner(7), Some(1));
        assert!(r.lit(0, 0) && !r.lit(6, 3) && r.lit(7, 0));
    }

    #[test]
    fn unsupported_characters_reject_whole_word() {
        assert!(rasterize("日本").is_none());
        assert!(rasterize("straße").is_none());
        assert!(rasterize("").is_some_and(|r| r.width() == 0));
    }

    #[test]
    fn typography_and_accents_fold() {
        assert_eq!(rasterize("don\u{2019}t"), rasterize("don't"));
        assert_eq!(rasterize("\u{201C}a\u{201D}"), rasterize("\"a\""));
        let plain = rasterize("e").map(|r| ascii(&r));
        let acute = rasterize("é").map(|r| ascii(&r));
        assert_ne!(plain, acute);
        assert_eq!(acute.as_ref().and_then(|a| a.first()).map(String::as_str), Some("...##."));
        // Body rows are unchanged by an accent.
        assert_eq!(
            plain.as_ref().and_then(|a| a.get(2..)),
            acute.as_ref().and_then(|a| a.get(2..))
        );
        assert_eq!(rasterize("É").map(|r| ascii(&r)), rasterize("E").map(|r| ascii(&r)));
        assert!(rasterize("être").is_some() && rasterize("Bruyère").is_some());
        let garcon = rasterize("garçon");
        let cedilla_x = garcon.as_ref().and_then(|r| r.glyphs.get(3)).map(|g| g.0 + 2);
        assert!(garcon.is_some_and(|r| cedilla_x.is_some_and(|x| r.lit(x, 7))));
    }

    #[test]
    fn condensing_narrows_without_changing_height() {
        let words = ["Metempsychosis.", "HELLO", "mummy", "—"];
        for w in words {
            let widths: Vec<usize> = (0..=MAX_CONDENSE)
                .filter_map(|l| rasterize_condensed(w, l).map(|r| r.width()))
                .collect();
            assert!(widths.windows(2).all(|p| p.get(1) <= p.first()), "{w}: {widths:?}");
            assert!(widths.last() < widths.first(), "{w} never narrowed: {widths:?}");
        }
        // Doubled stems merge: H `##..##` → `#..#`.
        let h = rasterize_condensed("H", 1).map(|r| ascii(&r));
        assert_eq!(h.as_ref().and_then(|a| a.first()).map(String::as_str), Some("#..#"));
        // Glyph spans stay aligned with characters, so focus coloring still works.
        let r = rasterize_condensed("mummy", 2);
        assert_eq!(r.map(|r| r.glyphs.len()), Some(5));
    }

    #[test]
    fn rasterize_fit_picks_widest_level_that_fits() {
        let full = rasterize("Metempsychosis.").map_or(0, |r| r.width());
        assert!(full > 90);
        let fitted = rasterize_fit("Metempsychosis.", 90);
        assert!(fitted.as_ref().is_some_and(|r| r.width() <= 90));
        assert_eq!(rasterize_fit("the", 90), rasterize("the"));
        assert!(rasterize_fit("Vondervotteimittiss.", 90).is_none());
    }

    #[test]
    fn invisible_characters() {
        assert!(is_invisible('\u{FEFF}') && is_invisible('\u{200B}') && is_invisible('\u{FE0E}'));
        assert!(is_invisible('\u{00AD}') && !is_invisible('-') && !is_invisible('a'));
    }

    #[test]
    fn split_to_fit_prefers_dashes_then_hyphenates() {
        let fit = |s: &str| rasterize_fit(s, 90).is_some();
        assert_eq!(split_to_fit("the".to_string(), 90), vec!["the"]);
        assert_eq!(split_to_fit("Metempsychosis.".to_string(), 90), vec!["Metempsychosis."]);
        assert_eq!(split_to_fit("日本語".to_string(), 4), vec!["日本語"]);

        let parts = split_to_fit("ourselves—that—is—incomprehensible".to_string(), 90);
        assert_eq!(parts.concat(), "ourselves—that—is—incomprehensible");
        assert!(parts.len() >= 2 && parts.iter().all(|p| fit(p)), "{parts:?}");
        assert!(parts.first().is_some_and(|p| p.ends_with('—')));

        let parts = split_to_fit("Vondervotteimittiss.".to_string(), 90);
        assert!(parts.len() == 2 && parts.iter().all(|p| fit(p)), "{parts:?}");
        assert!(parts.first().is_some_and(|p| p.ends_with('-')));
        assert_eq!(parts.concat().replacen('-', "", 1), "Vondervotteimittiss.");

        // Degenerate width still terminates with one glyph (+ hyphen) per chunk.
        let parts = split_to_fit("abc".to_string(), 1);
        assert_eq!(parts, vec!["a-", "b-", "c"]);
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
        let all: String = GLYPHS.iter().map(|(c, _)| *c).collect();
        for level in 0..=MAX_CONDENSE {
            println!("==== condense level {level}");
            for chunk in all.chars().collect::<Vec<_>>().chunks(12) {
                let s: String = chunk.iter().collect();
                if let Some(r) = rasterize_condensed(&s, level) {
                    for line in ascii(&r) {
                        println!("{}", line.replace('.', " "));
                    }
                }
            }
        }
    }
}

