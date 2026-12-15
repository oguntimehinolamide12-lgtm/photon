//! Tiny QR Code generator for Photon Remote — byte mode, ECC level M,
//! versions 1–12 (up to 287 bytes). No dependencies.
//!
//! Used for the pairing QR in the PC companion window (SVG) and in the
//! `photon remote` terminal output (ANSI blocks). The algorithm follows the
//! ISO/IEC 18004 layout (same construction as Nayuki's QR Code generator:
//! Reed–Solomon over GF(256) with polynomial 0x11D, 8 masks scored by the
//! standard penalty rules), ported to Rust for the daemon.

/// Row-major module grid, `true` = dark.
pub struct Qr {
    pub size: usize,
    pub modules: Vec<bool>,
    pub version: usize,
}

/// (total data codewords, group-1 blocks, group-2 blocks, EC codewords per block)
const BLOCKS_M: [(usize, usize, usize, usize); 13] = [
    (0, 0, 0, 0),
    (16, 1, 0, 10),
    (28, 1, 0, 16),
    (44, 1, 0, 26),
    (64, 2, 0, 18),
    (86, 2, 0, 24),
    (108, 4, 0, 16),
    (124, 4, 0, 18),
    (154, 2, 2, 22),
    (182, 3, 2, 22),
    (216, 4, 1, 26),
    (254, 1, 4, 30),
    (290, 6, 2, 22),
];
const MAX_VERSION: usize = 12;

const ALIGN: [&[usize]; 13] = [
    &[],
    &[],
    &[6, 18],
    &[6, 22],
    &[6, 26],
    &[6, 30],
    &[6, 34],
    &[6, 22, 38],
    &[6, 24, 42],
    &[6, 26, 46],
    &[6, 28, 50],
    &[6, 30, 54],
    &[6, 32, 58],
];

struct Grid {
    n: usize,
    m: Vec<bool>,
    func: Vec<bool>,
}

impl Grid {
    fn new(n: usize) -> Self {
        Grid { n, m: vec![false; n * n], func: vec![false; n * n] }
    }
    fn set_func(&mut self, x: usize, y: usize, v: bool) {
        self.m[y * self.n + x] = v;
        self.func[y * self.n + x] = true;
    }
}

fn push_bits(bits: &mut Vec<bool>, val: u32, len: usize) {
    for i in (0..len).rev() {
        bits.push((val >> i) & 1 != 0);
    }
}

/* ───────────────────────── Reed–Solomon ───────────────────────── */

fn gf_mul(a: u8, b: u8) -> u8 {
    let mut x = a as u16;
    let mut y = b as u16;
    let mut z = 0u16;
    for _ in 0..8 {
        if y & 1 != 0 {
            z ^= x;
        }
        let hi = x & 0x80;
        x = (x << 1) & 0xff;
        if hi != 0 {
            x ^= 0x11d;
        }
        y >>= 1;
    }
    z as u8
}

/// Coefficients (highest power first) of the generator polynomial ∏(x − αⁱ), i = 0..degree.
fn rs_divisor(degree: usize) -> Vec<u8> {
    let mut result = vec![0u8; degree];
    result[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            result[j] = gf_mul(result[j], root);
            if j + 1 < degree {
                result[j] ^= result[j + 1];
            }
        }
        root = gf_mul(root, 0x02);
    }
    result
}

fn rs_remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut result = vec![0u8; divisor.len()];
    for &b in data {
        let factor = b ^ result[0];
        result.remove(0);
        result.push(0);
        for i in 0..result.len() {
            result[i] ^= gf_mul(divisor[i], factor);
        }
    }
    result
}

/* ───────────────────────── function patterns ───────────────────────── */

fn format_bits(mask: usize) -> u32 {
    // ECC level M has format bits 00.
    let data = (0u32 << 3) | mask as u32;
    let mut rem = data;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    ((data << 10) | rem) ^ 0x5412
}

/// Positions of the two format-information copies, in bit order 0..14 (copy 1),
/// 0..14 (copy 2), then the always-dark module.
fn format_positions(n: usize) -> Vec<(usize, usize)> {
    let mut v = Vec::with_capacity(31);
    for i in 0..=5 {
        v.push((8, i));
    }
    v.push((8, 7));
    v.push((8, 8));
    v.push((7, 8));
    for i in 9..15 {
        v.push((14 - i, 8));
    }
    for i in 0..8 {
        v.push((n - 1 - i, 8));
    }
    for i in 8..15 {
        v.push((8, n - 15 + i));
    }
    v.push((8, n - 8));
    v
}

fn apply_format(m: &mut [bool], n: usize, bits: u32) {
    for (i, &(x, y)) in format_positions(n).iter().enumerate() {
        let idx = if i < 15 {
            i
        } else if i < 30 {
            i - 15
        } else {
            15
        };
        m[y * n + x] = if idx == 15 { true } else { (bits >> idx) & 1 != 0 };
    }
}

fn draw_version(g: &mut Grid, version: usize) {
    let n = g.n;
    let mut rem = version as u32;
    for _ in 0..12 {
        rem = (rem << 1) ^ ((rem >> 11) * 0x1f25);
    }
    let bits = ((version as u32) << 12) | rem;
    for i in 0..18 {
        let bit = (bits >> i) & 1 != 0;
        let a = n - 11 + i % 3;
        let b = i / 3;
        g.set_func(a, b, bit);
        g.set_func(b, a, bit);
    }
}

fn mask_on(mask: usize, x: usize, y: usize) -> bool {
    match mask {
        0 => (x + y) % 2 == 0,
        1 => y % 2 == 0,
        2 => x % 3 == 0,
        3 => (x + y) % 3 == 0,
        4 => (x / 3 + y / 2) % 2 == 0,
        5 => (x * y) % 2 + (x * y) % 3 == 0,
        6 => ((x * y) % 2 + (x * y) % 3) % 2 == 0,
        7 => ((x + y) % 2 + (x * y) % 3) % 2 == 0,
        _ => false,
    }
}

/// Standard mask-evaluation penalty (N1 adjacent runs, N2 2×2 blocks,
/// N3 finder-like patterns, N4 dark/light balance).
fn penalty(m: &[bool], n: usize) -> i32 {
    let mut score = 0i32;
    // N1: runs of ≥5 in rows and columns.
    for is_row in [true, false] {
        for a in 0..n {
            let mut run_color = false;
            let mut run_len = 0usize;
            for b in 0..n {
                let c = if is_row { m[a * n + b] } else { m[b * n + a] };
                if b == 0 || c != run_color {
                    run_color = c;
                    run_len = 1;
                } else {
                    run_len += 1;
                    if run_len == 5 {
                        score += 3;
                    } else if run_len > 5 {
                        score += 1;
                    }
                }
            }
        }
    }
    // N2: 2×2 blocks of one colour.
    for y in 0..n - 1 {
        for x in 0..n - 1 {
            let c = m[y * n + x];
            if c == m[y * n + x + 1] && c == m[(y + 1) * n + x] && c == m[(y + 1) * n + x + 1] {
                score += 3;
            }
        }
    }
    // N3: 1:1:3:1:1 finder-like pattern preceded or followed by four light modules.
    let at = |row: bool, a: usize, b: usize| -> bool {
        // out-of-bounds counts as light
        if a >= n || b >= n {
            return false;
        }
        if row {
            m[a * n + b]
        } else {
            m[b * n + a]
        }
    };
    for row in [true, false] {
        for a in 0..n {
            for b in 0..n.saturating_sub(6) {
                if at(row, a, b)
                    && !at(row, a, b + 1)
                    && at(row, a, b + 2)
                    && at(row, a, b + 3)
                    && at(row, a, b + 4)
                    && !at(row, a, b + 5)
                    && at(row, a, b + 6)
                {
                    let mut before = 0;
                    for k in 1..=4 {
                        if b < k || !at(row, a, b - k) {
                            before += 1;
                        }
                    }
                    let mut after = 0;
                    for k in 7..=10 {
                        if b + k >= n || !at(row, a, b + k) {
                            after += 1;
                        }
                    }
                    if before == 4 || after == 4 {
                        score += 40;
                    }
                }
            }
        }
    }
    // N4: dark/light balance.
    let dark = m.iter().filter(|&&c| c).count() as i32;
    let total = (n * n) as i32;
    let k = ((dark * 20 - total * 10).abs() + total - 1) / total - 1;
    score += k * 10;
    score
}

/* ───────────────────────── encoder ───────────────────────── */

/// Encode `text` as a QR symbol (byte mode, ECC M). Returns `None` if the
/// text is longer than version 12 can hold (287 bytes).
pub fn encode(text: &str) -> Option<Qr> {
    let data = text.as_bytes();
    let mut version = 0usize;
    for v in 1..=MAX_VERSION {
        let count_bits = if v <= 9 { 8 } else { 16 };
        if 4 + count_bits + data.len() * 8 <= BLOCKS_M[v].0 * 8 {
            version = v;
            break;
        }
    }
    if version == 0 {
        return None;
    }
    let n = 17 + 4 * version;
    let mut g = Grid::new(n);

    // Timing patterns first; finder patterns overwrite their ends.
    for i in 0..n {
        g.set_func(6, i, i % 2 == 0);
        g.set_func(i, 6, i % 2 == 0);
    }
    for &(cx, cy) in &[(3usize, 3usize), (n - 4, 3), (3, n - 4)] {
        for dy in -4i32..=4 {
            for dx in -4i32..=4 {
                let x = cx as i32 + dx;
                let y = cy as i32 + dy;
                if x < 0 || y < 0 || x as usize >= n || y as usize >= n {
                    continue;
                }
                let dist = dx.abs().max(dy.abs());
                g.set_func(x as usize, y as usize, dist != 2 && dist != 4);
            }
        }
    }
    // Alignment patterns (skip the three that would sit on finder patterns).
    let pos = ALIGN[version];
    if !pos.is_empty() {
        let k = pos.len();
        for i in 0..k {
            for j in 0..k {
                if (i == 0 && j == 0) || (i == 0 && j == k - 1) || (i == k - 1 && j == 0) {
                    continue;
                }
                let cx = pos[i] as i32;
                let cy = pos[j] as i32;
                for dy in -2i32..=2 {
                    for dx in -2i32..=2 {
                        let dark = dx.abs().max(dy.abs()) != 1;
                        g.set_func((cx + dx) as usize, (cy + dy) as usize, dark);
                    }
                }
            }
        }
    }
    // Reserve the format-information modules (values are applied per mask later).
    for &(x, y) in &format_positions(n) {
        g.set_func(x, y, false);
    }
    if version >= 7 {
        draw_version(&mut g, version);
    }

    // Bit stream: mode 0100 (byte), character count, bytes, terminator, padding.
    let (data_total, g1, g2, ec_len) = BLOCKS_M[version];
    let count_bits = if version <= 9 { 8 } else { 16 };
    let mut bits: Vec<bool> = Vec::with_capacity(data_total * 8);
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, data.len() as u32, count_bits);
    for &b in data {
        push_bits(&mut bits, b as u32, 8);
    }
    let cap = data_total * 8;
    let term = 4.min(cap - bits.len());
    for _ in 0..term {
        bits.push(false);
    }
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut cw: Vec<u8> = Vec::with_capacity(data_total);
    for chunk in bits.chunks(8) {
        let mut v = 0u8;
        for &b in chunk {
            v = (v << 1) | b as u8;
        }
        cw.push(v);
    }
    let mut pad = 0xecu8;
    while cw.len() < data_total {
        cw.push(pad);
        pad ^= 0xec ^ 0x11;
    }

    // Split into blocks, add Reed–Solomon parity, interleave.
    let num_blocks = g1 + g2;
    let short_len = data_total / num_blocks;
    let mut blocks: Vec<Vec<u8>> = Vec::with_capacity(num_blocks);
    let mut ec_blocks: Vec<Vec<u8>> = Vec::with_capacity(num_blocks);
    let mut at = 0usize;
    let divisor = rs_divisor(ec_len);
    for i in 0..num_blocks {
        let len = if i < g1 { short_len } else { short_len + 1 };
        let block: Vec<u8> = cw[at..at + len].to_vec();
        at += len;
        ec_blocks.push(rs_remainder(&block, &divisor));
        blocks.push(block);
    }
    let mut stream: Vec<bool> = Vec::with_capacity(data_total * 8 + ec_len * num_blocks * 8);
    for i in 0..=short_len {
        for b in &blocks {
            if i < b.len() {
                push_bits(&mut stream, b[i] as u32, 8);
            }
        }
    }
    for i in 0..ec_len {
        for e in &ec_blocks {
            push_bits(&mut stream, e[i] as u32, 8);
        }
    }

    // Place the codewords in the two-column zigzag.
    let mut i = 0usize;
    let mut right = n as i32 - 1;
    while right >= 1 {
        if right == 6 {
            right = 5;
        }
        for vert in 0..n {
            for j in 0..2 {
                let x = (right - j as i32) as usize;
                let upward = ((right + 1) & 2) == 0;
                let y = if upward { n - 1 - vert } else { vert };
                if !g.func[y * n + x] {
                    if i < stream.len() {
                        g.m[y * n + x] = stream[i];
                    }
                    i += 1;
                }
            }
        }
        right -= 2;
    }

    // Evaluate all 8 masks on copies, keep the lowest penalty.
    let base = g.m.clone();
    let mut best: Option<(i32, Vec<bool>)> = None;
    for mask in 0..8 {
        let mut m = base.clone();
        for y in 0..n {
            for x in 0..n {
                if !g.func[y * n + x] && mask_on(mask, x, y) {
                    m[y * n + x] = !m[y * n + x];
                }
            }
        }
        apply_format(&mut m, n, format_bits(mask));
        let p = penalty(&m, n);
        if best.as_ref().map(|b| p < b.0).unwrap_or(true) {
            best = Some((p, m));
        }
    }
    let modules = best?.1;
    Some(Qr { size: n, modules, version })
}

impl Qr {
    /// Self-contained SVG: quiet-zone border in module units, one path for the dark modules.
    pub fn svg(&self, quiet: usize, dark: &str, light: &str) -> String {
        let n = self.size;
        let full = n + quiet * 2;
        let mut path = String::with_capacity(self.modules.len() * 8);
        for y in 0..n {
            for x in 0..n {
                if self.modules[y * n + x] {
                    path.push_str(&format!("M{},{}h1v1h-1z", x + quiet, y + quiet));
                }
            }
        }
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {full} {full}" shape-rendering="crispEdges" role="img" aria-label="Pairing QR code"><rect width="{full}" height="{full}" fill="{light}"/><path d="{path}" fill="{dark}"/></svg>"##
        )
    }

    /// ANSI half-block rendering for terminals: dark modules as black cells,
    /// light modules as white cells (two spaces per module).
    pub fn terminal(&self) -> String {
        const Q: usize = 2;
        let n = self.size;
        let mut out = String::new();
        for row in 0..n + Q * 2 {
            out.push_str("\x1b[0m");
            for col in 0..n + Q * 2 {
                let dark = row >= Q && row < n + Q && col >= Q && col < n + Q && self.modules[(row - Q) * n + (col - Q)];
                out.push_str(if dark { "\x1b[40m  " } else { "\x1b[107m  " });
            }
            out.push_str("\x1b[0m\n");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    include!("qr_refs.rs");

    fn grid_text(q: &Qr) -> Vec<String> {
        (0..q.size)
            .map(|y| (0..q.size).map(|x| if q.modules[y * q.size + x] { '#' } else { '.' }).collect())
            .collect()
    }

    fn yt(n: usize) -> String { "y".repeat(n) }
    fn zt(n: usize) -> String { "z".repeat(n) }
    fn wt(n: usize) -> String { "w".repeat(n) }

    #[test]
    fn matches_reference_matrices() {
        // Reference matrices generated with qrcodegen 1.8.0 (byte mode, ECC M);
        // the payloads below must match the ones in qr_refs.rs exactly.
        let v11 = format!("https://kyouka-v2.tail3f0e29.ts.net/apps/remote/#{}", yt(180));
        let v12 = format!("https://kyouka-v2.{}.ts.net/apps/remote/#{}", zt(59), wt(168));
        let cases: Vec<(String, usize, &str)> = vec![
            ("https://a.example/".to_string(), 2, REF_V2),
            ("https://kyouka-v2.tail3f0e29.ts.net/apps/remote/#code=Z6A3ZB".to_string(), 4, REF_V4),
            ("https://kyouka-v2-tailnet-name-with-a-rather-long-magicdns-hostname.tail3f0e29.ts.net/apps/remote/#code=Q7M4KP".to_string(), 7, REF_V7),
            (format!("https://kyouka-v2.tail3f0e29.ts.net/apps/remote/?screen=pair&from=companion-window&pad={}", "x".repeat(34)), 7, REF_V7B),
            (v11, 11, REF_V11),
            (v12, 12, REF_V12),
        ];
        for (text, version, reference) in cases {
            let q = encode(&text).expect("encodes");
            assert_eq!(q.version, version, "version for {:?}", &text[..24.min(text.len())]);
            let want: Vec<String> = reference.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
            assert_eq!(grid_text(&q), want, "matrix differs for {:?}", &text[..24.min(text.len())]);
        }
    }

    #[test]
    fn max_payload_per_version_fits_and_next_length_does_not() {
        for v in 1..=MAX_VERSION {
            let cap = 4 + if v <= 9 { 8 } else { 16 };
            let max_bytes = (BLOCKS_M[v].0 * 8 - cap) / 8;
            let q = encode(&"a".repeat(max_bytes)).unwrap_or_else(|| panic!("version {} should encode {} bytes", v, max_bytes));
            assert_eq!(q.version, v, "{} bytes should use version {}", max_bytes, v);
            if v < MAX_VERSION {
                let q2 = encode(&"a".repeat(max_bytes + 1)).unwrap();
                assert!(q2.version > v);
            }
        }
        assert!(encode(&"x".repeat(288)).is_none());
        assert!(encode(&"x".repeat(287)).is_some());
    }

    #[test]
    fn function_pattern_area_matches_codeword_table() {
        // Non-function modules must equal total codewords * 8 + remainder bits.
        let remainders = [0usize, 0, 7, 7, 7, 7, 7, 0, 0, 0, 0, 0, 0];
        for v in 1..=MAX_VERSION {
            let n = 17 + 4 * v;
            let mut g = Grid::new(n);
            for i in 0..n {
                g.set_func(6, i, i % 2 == 0);
                g.set_func(i, 6, i % 2 == 0);
            }
            for &(cx, cy) in &[(3usize, 3usize), (n - 4, 3), (3, n - 4)] {
                for dy in -4i32..=4 {
                    for dx in -4i32..=4 {
                        let x = cx as i32 + dx;
                        let y = cy as i32 + dy;
                        if x >= 0 && y >= 0 && (x as usize) < n && (y as usize) < n {
                            let d = dx.abs().max(dy.abs());
                            g.set_func(x as usize, y as usize, d != 2 && d != 4);
                        }
                    }
                }
            }
            let pos = ALIGN[v];
            if !pos.is_empty() {
                let k = pos.len();
                for i in 0..k {
                    for j in 0..k {
                        if (i == 0 && j == 0) || (i == 0 && j == k - 1) || (i == k - 1 && j == 0) {
                            continue;
                        }
                        for dy in -2i32..=2 {
                            for dx in -2i32..=2 {
                                let x = (pos[i] as i32 + dx) as usize;
                                let y = (pos[j] as i32 + dy) as usize;
                                g.set_func(x, y, dx.abs().max(dy.abs()) != 1);
                            }
                        }
                    }
                }
            }
            for &(x, y) in &format_positions(n) {
                g.set_func(x, y, false);
            }
            let mut version_state = Grid { n, m: vec![false; n * n], func: vec![false; n * n] };
            version_state.n = n;
            if v >= 7 {
                super::draw_version(&mut version_state, v);
                g.func.iter_mut().zip(version_state.func.iter()).for_each(|(a, b)| *a |= *b);
            }
            let free = g.func.iter().filter(|&&f| !f).count();
            let (data, g1, g2, ec) = BLOCKS_M[v];
            let expected = (data + ec * (g1 + g2)) * 8 + remainders[v];
            assert_eq!(free, expected, "data capacity for version {}", v);
        }
    }

    #[test]
    fn svg_and_terminal_render() {
        let q = encode("https://a.example/").unwrap();
        let svg = q.svg(4, "#000", "#fff");
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("viewBox=\"0 0 33 33\""));
        let dark = q.modules.iter().filter(|&&b| b).count();
        assert_eq!(svg.matches("h1v1h-1z").count(), dark);
        let term = q.terminal();
        assert!(term.contains("\x1b[40m") && term.contains("\x1b[107m"));
        assert_eq!(term.lines().count(), q.size + 4);
    }
}
