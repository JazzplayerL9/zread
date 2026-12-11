//! Minimal pure-Rust ISO/IEC 18004 QR Code encoder (Versions 1–4, Byte mode, ECC Level L).
//! Renders compactly to terminal lines using Unicode half-blocks (`▀`, `▄`, `█`, ` `).

#[derive(Debug, Clone)]
pub struct QrCode {
    pub size: usize,
    modules: Vec<bool>,
}

struct VersionSpec {
    version: usize,
    size: usize,
    data_codewords: usize,
    ec_codewords: usize,
    align_pos: Option<usize>,
}

const SPECS: [VersionSpec; 4] = [
    VersionSpec {
        version: 1,
        size: 21,
        data_codewords: 19,
        ec_codewords: 7,
        align_pos: None,
    },
    VersionSpec {
        version: 2,
        size: 25,
        data_codewords: 34,
        ec_codewords: 10,
        align_pos: Some(18),
    },
    VersionSpec {
        version: 3,
        size: 29,
        data_codewords: 55,
        ec_codewords: 15,
        align_pos: Some(22),
    },
    VersionSpec {
        version: 4,
        size: 33,
        data_codewords: 80,
        ec_codewords: 20,
        align_pos: Some(26),
    },
];

impl QrCode {
    pub fn encode(data: &str) -> Option<Self> {
        let upper = data.to_ascii_uppercase();
        let use_alnum = upper.chars().all(|c| alnum_value(c).is_some());

        let spec = if use_alnum {
            // Alphanumeric mode: 4-bit mode + 9-bit count + 11 bits per pair + 6 bits per odd char.
            let n = upper.len();
            let bit_len = 4 + 9 + (n / 2) * 11 + (n % 2) * 6;
            let needed_bytes = bit_len.div_ceil(8);
            SPECS.iter().find(|s| needed_bytes <= s.data_codewords)?
        } else {
            let bytes = data.as_bytes();
            SPECS
                .iter()
                .find(|s| bytes.len() + 2 <= s.data_codewords)?
        };

        let mut codewords = if use_alnum {
            encode_alnum_mode(&upper, spec.data_codewords)
        } else {
            encode_byte_mode(data.as_bytes(), spec.data_codewords)
        };
        let ec = reed_solomon_ec(&codewords, spec.ec_codewords);
        codewords.extend_from_slice(&ec);

        let size = spec.size;
        let mut grid = vec![false; size * size];
        let mut reserved = vec![false; size * size];

        place_finder(&mut grid, &mut reserved, size, 0, 0);
        place_finder(&mut grid, &mut reserved, size, size - 7, 0);
        place_finder(&mut grid, &mut reserved, size, 0, size - 7);

        if let Some(ap) = spec.align_pos {
            place_alignment(&mut grid, &mut reserved, size, ap, ap);
        }

        // Timing patterns
        for i in 8..(size - 8) {
            let dark = i % 2 == 0;
            set_mod(&mut grid, &mut reserved, size, i, 6, dark);
            set_mod(&mut grid, &mut reserved, size, 6, i, dark);
        }

        // Dark module
        set_mod(&mut grid, &mut reserved, size, 8, 4 * spec.version + 9, true);

        // Reserve format info areas
        for i in 0..9 {
            reserve_only(&mut reserved, size, 8, i);
            reserve_only(&mut reserved, size, i, 8);
        }
        for i in (size - 8)..size {
            reserve_only(&mut reserved, size, i, 8);
            reserve_only(&mut reserved, size, 8, i);
        }

        // Place data + EC bits in zigzag columns
        let mut bit_idx = 0usize;
        let total_bits = codewords.len() * 8;
        let mut col = size.saturating_sub(1);
        let mut upward = true;

        loop {
            if col == 6 {
                col = 5;
            }
            for step in 0..size {
                let row = if upward { size - 1 - step } else { step };
                for dx in 0..2 {
                    let x = col.saturating_sub(dx);
                    let idx = row * size + x;
                    if reserved.get(idx).copied().unwrap_or(true) {
                        continue;
                    }
                    let bit = if bit_idx < total_bits {
                        let cw = codewords.get(bit_idx / 8).copied().unwrap_or(0);
                        ((cw >> (7 - (bit_idx % 8))) & 1) != 0
                    } else {
                        false
                    };
                    bit_idx += 1;
                    // Apply Mask 0: (row + x) % 2 == 0
                    let masked = if (row + x) % 2 == 0 { !bit } else { bit };
                    if let Some(cell) = grid.get_mut(idx) {
                        *cell = masked;
                    }
                }
            }
            if col < 2 {
                break;
            }
            col -= 2;
            upward = !upward;
        }

        // Format bits for ECC Level L (01) + Mask 0 (000) -> 5-bit value 01000 = 8 -> BCH + XOR 0x5412 = 0x77C4.
        place_format_info(&mut grid, size, 0x77C4);

        Some(Self {
            size,
            modules: grid,
        })
    }

    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        if x >= self.size || y >= self.size {
            return false;
        }
        self.modules.get(y * self.size + x).copied().unwrap_or(false)
    }

    /// Render to compact terminal lines using Unicode half-blocks (`▀`, `▄`, `█`, ` `).
    /// `quiet_y` controls vertical quiet-zone modules (1 = 12 rows for V1, 0 = 11 rows for V1).
    pub fn to_half_block_lines_with_quiet(&self, quiet_y: usize) -> Vec<String> {
        let quiet_x = 1usize;
        let total_w = self.size + quiet_x * 2;
        let total_h = self.size + quiet_y * 2;
        let mut lines = Vec::with_capacity(total_h.div_ceil(2));
        let is_light = |x: usize, y: usize| -> bool {
            if x < quiet_x || y < quiet_y || x >= quiet_x + self.size || y >= quiet_y + self.size {
                true
            } else {
                !self.is_dark(x - quiet_x, y - quiet_y)
            }
        };

        let mut y = 0;
        while y < total_h {
            let mut row = String::with_capacity(total_w * 3);
            for x in 0..total_w {
                let top_light = is_light(x, y);
                let bot_light = if y + 1 < total_h {
                    is_light(x, y + 1)
                } else {
                    true
                };
                let ch = match (top_light, bot_light) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                };
                row.push(ch);
            }
            lines.push(row);
            y += 2;
        }
        lines
    }

    #[cfg(test)]
    pub fn to_half_block_lines(&self) -> Vec<String> {
        self.to_half_block_lines_with_quiet(1)
    }
}

fn set_mod(grid: &mut [bool], reserved: &mut [bool], size: usize, x: usize, y: usize, dark: bool) {
    let idx = y * size + x;
    if let Some(c) = grid.get_mut(idx) {
        *c = dark;
    }
    if let Some(r) = reserved.get_mut(idx) {
        *r = true;
    }
}

fn reserve_only(reserved: &mut [bool], size: usize, x: usize, y: usize) {
    if let Some(r) = reserved.get_mut(y * size + x) {
        *r = true;
    }
}

fn place_finder(grid: &mut [bool], reserved: &mut [bool], size: usize, ox: usize, oy: usize) {
    for dy in -1isize..=7 {
        for dx in -1isize..=7 {
            let x = ox as isize + dx;
            let y = oy as isize + dy;
            if x < 0 || y < 0 || x >= size as isize || y >= size as isize {
                continue;
            }
            let dark = (0..=6).contains(&dx)
                && (0..=6).contains(&dy)
                && (dx == 0 || dx == 6 || dy == 0 || dy == 6 || ((2..=4).contains(&dx) && (2..=4).contains(&dy)));
            set_mod(grid, reserved, size, x as usize, y as usize, dark);
        }
    }
}

fn place_alignment(grid: &mut [bool], reserved: &mut [bool], size: usize, cx: usize, cy: usize) {
    for dy in -2isize..=2 {
        for dx in -2isize..=2 {
            let x = (cx as isize + dx) as usize;
            let y = (cy as isize + dy) as usize;
            let dark = dx.abs().max(dy.abs()) != 1;
            set_mod(grid, reserved, size, x, y, dark);
        }
    }
}

fn place_format_info(grid: &mut [bool], size: usize, bits: u16) {
    let bit = |i: usize| ((bits >> i) & 1) != 0;
    let set = |g: &mut [bool], x: usize, y: usize, val: bool| {
        if let Some(c) = g.get_mut(y * size + x) {
            *c = val;
        }
    };

    // Around top-left finder
    for i in 0..=5 {
        set(grid, 8, i, bit(14 - i));
    }
    set(grid, 8, 7, bit(8));
    set(grid, 8, 8, bit(7));
    set(grid, 7, 8, bit(6));
    for i in 0..=5 {
        set(grid, 5 - i, 8, bit(5 - i));
    }

    // Bottom-left and top-right copies
    for i in 0..7 {
        set(grid, 8, size - 1 - i, bit(14 - i));
    }
    for i in 0..8 {
        set(grid, size - 8 + i, 8, bit(7 - i));
    }
}

fn alnum_value(c: char) -> Option<u16> {
    match c {
        '0'..='9' => Some(c as u16 - '0' as u16),
        'A'..='Z' => Some(c as u16 - 'A' as u16 + 10),
        ' ' => Some(36),
        '$' => Some(37),
        '%' => Some(38),
        '*' => Some(39),
        '+' => Some(40),
        '-' => Some(41),
        '.' => Some(42),
        '/' => Some(43),
        ':' => Some(44),
        _ => None,
    }
}

fn encode_alnum_mode(text: &str, capacity: usize) -> Vec<u8> {
    let mut bits: Vec<bool> = Vec::with_capacity(capacity * 8);
    // Mode indicator: Alphanumeric = 0010
    push_bits(&mut bits, 0b0010, 4);
    // Character count (9 bits for versions 1–9)
    push_bits(&mut bits, text.len() as u16, 9);
    let vals: Vec<u16> = text.chars().filter_map(alnum_value).collect();
    for pair in vals.chunks(2) {
        if let [a, b] = pair {
            push_bits(&mut bits, a * 45 + b, 11);
        } else if let [a] = pair {
            push_bits(&mut bits, *a, 6);
        }
    }
    finish_data_bits(bits, capacity)
}

fn encode_byte_mode(bytes: &[u8], capacity: usize) -> Vec<u8> {
    let mut bits: Vec<bool> = Vec::with_capacity(capacity * 8);
    // Mode indicator: Byte = 0100
    push_bits(&mut bits, 0b0100, 4);
    // Character count (8 bits for versions 1–9)
    push_bits(&mut bits, bytes.len() as u16, 8);
    for &b in bytes {
        push_bits(&mut bits, u16::from(b), 8);
    }
    finish_data_bits(bits, capacity)
}

fn finish_data_bits(mut bits: Vec<bool>, capacity: usize) -> Vec<u8> {
    // Terminator (up to 4 zero bits)
    let rem = (capacity * 8).saturating_sub(bits.len()).min(4);
    bits.extend(std::iter::repeat_n(false, rem));
    // Pad to byte boundary
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }

    let mut out = Vec::with_capacity(capacity);
    for chunk in bits.chunks(8) {
        let mut byte = 0u8;
        for (i, &b) in chunk.iter().enumerate() {
            if b {
                byte |= 1 << (7 - i);
            }
        }
        out.push(byte);
    }

    let pad_bytes = [0xECu8, 0x11u8];
    let mut pad_i = 0;
    while out.len() < capacity {
        if let Some(&pb) = pad_bytes.get(pad_i % 2) {
            out.push(pb);
        }
        pad_i += 1;
    }
    out
}

fn push_bits(bits: &mut Vec<bool>, val: u16, count: usize) {
    for i in (0..count).rev() {
        bits.push(((val >> i) & 1) != 0);
    }
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            p ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D; // x^8 + x^4 + x^3 + x^2 + 1 (0x11D)
        }
        b >>= 1;
    }
    p
}

fn reed_solomon_ec(data: &[u8], ec_len: usize) -> Vec<u8> {
    // Build generator polynomial prod_{i=0..ec_len}(x - alpha^i)
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..ec_len {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &g) in poly.iter().enumerate() {
            if let Some(slot) = next.get_mut(i) {
                *slot ^= g;
            }
            if let Some(slot) = next.get_mut(i + 1) {
                *slot ^= gf_mul(g, root);
            }
        }
        poly = next;
        root = gf_mul(root, 2);
    }

    let mut rem = vec![0u8; ec_len];
    for &byte in data {
        let factor = byte ^ rem.first().copied().unwrap_or(0);
        rem.rotate_left(1);
        if let Some(last) = rem.last_mut() {
            *last = 0;
        }
        for i in 0..ec_len {
            if let (Some(r), Some(&g)) = (rem.get_mut(i), poly.get(i + 1)) {
                *r ^= gf_mul(g, factor);
            }
        }
    }
    rem
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_encodes_lan_url_and_finder_patterns() {
        let qr = QrCode::encode("http://10.0.0.35:8080");
        assert!(qr.is_some());
        if let Some(code) = qr {
            assert_eq!(code.size, 21); // Version 1 via Alphanumeric mode (21 chars <= 25)!
            assert!(code.is_dark(0, 0));
            assert!(code.is_dark(3, 3));
            assert!(!code.is_dark(1, 1));
            // Half-block rendering fits compactly in 12 rows
            let lines = code.to_half_block_lines();
            assert_eq!(lines.len(), 12);
        }
        assert!(QrCode::encode("short").is_some_and(|c| c.size == 21));
        assert!(QrCode::encode(&"a".repeat(120)).is_none());
    }
}
