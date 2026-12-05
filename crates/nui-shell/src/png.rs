//! Minimal PNG reader: 8-bit, non-interlaced, RGB or RGBA.
//!
//! A setup window has to show the app icon before anything is installed, so the
//! bytes ride along inside the setup binary and are decoded here. Everything
//! outside the subset an icon needs — 16-bit samples, palettes, interlacing,
//! chunk CRCs, APNG — is refused by name instead of half-supported. There is no
//! encoder: the icon is authored once and shipped.

/// Decoded pixels, straight (not premultiplied) alpha, top row first.
#[derive(Clone)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image {}x{} ({} bytes)", self.width, self.height, self.rgba.len())
    }
}

impl Image {
    /// Spread colour into the fully transparent pixels.
    ///
    /// The image quad is sampled bilinearly over straight alpha, so a
    /// transparent pixel's colour still reaches the edge: an icon whose corners
    /// are `#ffffff00` gets a white halo against a dark window. Filling those
    /// pixels from their neighbours keeps the outline clean without touching the
    /// alpha the blend uses.
    pub fn bleed_transparent_rgb(&mut self) {
        let (w, h) = (self.width as usize, self.height as usize);
        if w == 0 || h == 0 {
            return;
        }
        let mut filled: Vec<bool> = self.rgba.chunks_exact(4).map(|p| p[3] != 0).collect();
        loop {
            let src = self.rgba.clone();
            let known = filled.clone();
            let mut changed = 0usize;
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    if known[i] {
                        continue;
                    }
                    let mut r = 0u32;
                    let mut g = 0u32;
                    let mut b = 0u32;
                    let mut n = 0u32;
                    let neighbours = [
                        if x > 0 { Some(i - 1) } else { None },
                        if x + 1 < w { Some(i + 1) } else { None },
                        if y > 0 { Some(i - w) } else { None },
                        if y + 1 < h { Some(i + w) } else { None },
                    ];
                    for j in neighbours.into_iter().flatten() {
                        if known[j] {
                            r += src[j * 4] as u32;
                            g += src[j * 4 + 1] as u32;
                            b += src[j * 4 + 2] as u32;
                            n += 1;
                        }
                    }
                    if n == 0 {
                        continue;
                    }
                    self.rgba[i * 4] = (r / n) as u8;
                    self.rgba[i * 4 + 1] = (g / n) as u8;
                    self.rgba[i * 4 + 2] = (b / n) as u8;
                    filled[i] = true;
                    changed += 1;
                }
            }
            if changed == 0 {
                return;
            }
        }
    }
}

fn be_u32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn fourcc(kind: &[u8]) -> String {
    kind.iter().map(|b| if b.is_ascii_graphic() { *b as char } else { '?' }).collect()
}

/// Decode a PNG into straight-alpha RGBA8.
pub fn decode(data: &[u8]) -> Result<Image, String> {
    const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if data.len() < 8 || &data[..8] != SIGNATURE {
        return Err("not a PNG (bad signature)".to_string());
    }
    let mut pos = 8usize;
    let mut header: Option<(u32, u32, u8)> = None;
    let mut idat: Vec<u8> = Vec::new();
    while pos + 8 <= data.len() {
        let len = be_u32(&data[pos..pos + 4]) as usize;
        let kind = &data[pos + 4..pos + 8];
        let body = pos + 8;
        let end = body + len;
        if end + 4 > data.len() {
            return Err(format!("PNG chunk {} runs past the end of the file", fourcc(kind)));
        }
        match kind {
            b"IHDR" => {
                if len != 13 {
                    return Err(format!("IHDR is {len} bytes, expected 13"));
                }
                let w = be_u32(&data[body..]);
                let h = be_u32(&data[body + 4..]);
                let depth = data[body + 8];
                let color = data[body + 9];
                let (compression, filter, interlace) =
                    (data[body + 10], data[body + 11], data[body + 12]);
                if w == 0 || h == 0 {
                    return Err(format!("PNG is {w}x{h}"));
                }
                if depth != 8 {
                    return Err(format!("{depth}-bit PNG: only 8-bit samples are supported"));
                }
                if color != 2 && color != 6 {
                    return Err(format!(
                        "PNG colour type {color}: only RGB (2) and RGBA (6) are supported"
                    ));
                }
                if compression != 0 || filter != 0 {
                    return Err(format!(
                        "PNG compression {compression} / filter {filter}: only the default methods are supported"
                    ));
                }
                if interlace != 0 {
                    return Err("interlaced PNG: not supported".to_string());
                }
                header = Some((w, h, color));
            }
            b"IDAT" => idat.extend_from_slice(&data[body..end]),
            b"IEND" => break,
            _ => {}
        }
        pos = end + 4;
    }
    let (width, height, color) = header.ok_or("PNG has no IHDR")?;
    let bpp = if color == 6 { 4 } else { 3 };
    let stride = width as usize * bpp;
    let expected = (stride + 1) * height as usize;
    let raw = inflate(&idat)?;
    if raw.len() != expected {
        return Err(format!("decompressed {} bytes, expected {expected}", raw.len()));
    }

    let mut rows = vec![0u8; stride * height as usize];
    for row in 0..height as usize {
        let filter = raw[row * (stride + 1)];
        let src = &raw[row * (stride + 1) + 1..row * (stride + 1) + 1 + stride];
        let (done, rest) = rows.split_at_mut(row * stride);
        let cur = &mut rest[..stride];
        let prev: Option<&[u8]> = if row == 0 { None } else { Some(&done[(row - 1) * stride..]) };
        for i in 0..stride {
            let a = if i >= bpp { cur[i - bpp] as i32 } else { 0 };
            let b = prev.map(|p| p[i] as i32).unwrap_or(0);
            let c = if i >= bpp { prev.map(|p| p[i - bpp] as i32).unwrap_or(0) } else { 0 };
            let x = src[i] as i32;
            let v = match filter {
                0 => x,
                1 => x + a,
                2 => x + b,
                3 => x + (a + b) / 2,
                4 => {
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    x + if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                other => return Err(format!("row {row}: filter type {other}")),
            };
            cur[i] = v as u8;
        }
    }

    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for px in rows.chunks_exact(bpp) {
        rgba.extend_from_slice(&px[..3]);
        rgba.push(if bpp == 4 { px[3] } else { 255 });
    }
    Ok(Image { width, height, rgba })
}

// ---- zlib / deflate (RFC 1950 / 1951) -------------------------------------

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const CODE_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

struct State<'a> {
    data: &'a [u8],
    pos: usize,
    bitbuf: u32,
    bitcnt: u32,
    out: Vec<u8>,
}

impl State<'_> {
    fn bits(&mut self, need: u32) -> Result<u32, String> {
        let mut val = 0u32;
        for i in 0..need {
            if self.bitcnt == 0 {
                if self.pos >= self.data.len() {
                    return Err("deflate: input ran out".to_string());
                }
                self.bitbuf = self.data[self.pos] as u32;
                self.pos += 1;
                self.bitcnt = 8;
            }
            val |= (self.bitbuf & 1) << i;
            self.bitbuf >>= 1;
            self.bitcnt -= 1;
        }
        Ok(val)
    }

    fn to_byte_boundary(&mut self) {
        self.bitbuf = 0;
        self.bitcnt = 0;
    }

    fn stored(&mut self) -> Result<(), String> {
        self.to_byte_boundary();
        if self.pos + 4 > self.data.len() {
            return Err("deflate: stored block header ran out".to_string());
        }
        let len = u16::from_le_bytes([self.data[self.pos], self.data[self.pos + 1]]) as usize;
        let nlen = u16::from_le_bytes([self.data[self.pos + 2], self.data[self.pos + 3]]) as usize;
        if len != !nlen & 0xffff {
            return Err("deflate: stored block length check failed".to_string());
        }
        self.pos += 4;
        if self.pos + len > self.data.len() {
            return Err("deflate: stored block ran out".to_string());
        }
        self.out.extend_from_slice(&self.data[self.pos..self.pos + len]);
        self.pos += len;
        Ok(())
    }

    fn codes(&mut self, lit: &Huffman, dist: &Huffman) -> Result<(), String> {
        loop {
            let sym = lit.decode(self)?;
            match sym {
                0..=255 => self.out.push(sym as u8),
                256 => return Ok(()),
                _ => {
                    let idx = (sym - 257) as usize;
                    if idx >= LEN_BASE.len() {
                        return Err(format!("deflate: length symbol {sym}"));
                    }
                    let len = LEN_BASE[idx] as usize + self.bits(LEN_EXTRA[idx] as u32)? as usize;
                    let dsym = dist.decode(self)? as usize;
                    if dsym >= DIST_BASE.len() {
                        return Err(format!("deflate: distance symbol {dsym}"));
                    }
                    let back =
                        DIST_BASE[dsym] as usize + self.bits(DIST_EXTRA[dsym] as u32)? as usize;
                    if back > self.out.len() {
                        return Err(format!(
                            "deflate: copy {back} bytes back, only {} written",
                            self.out.len()
                        ));
                    }
                    let start = self.out.len() - back;
                    for k in 0..len {
                        let b = self.out[start + k];
                        self.out.push(b);
                    }
                }
            }
        }
    }

    fn dynamic(&mut self) -> Result<(Huffman, Huffman), String> {
        let hlit = self.bits(5)? as usize + 257;
        let hdist = self.bits(5)? as usize + 1;
        let hclen = self.bits(4)? as usize + 4;
        if hlit > 286 || hdist > 30 {
            return Err(format!("deflate: {hlit} literal / {hdist} distance codes"));
        }
        let mut clens = [0u8; 19];
        for slot in CODE_ORDER.iter().take(hclen) {
            clens[*slot] = self.bits(3)? as u8;
        }
        let code_len = Huffman::new(&clens)?;
        let mut lengths = vec![0u8; hlit + hdist];
        let mut i = 0;
        while i < lengths.len() {
            let sym = code_len.decode(self)?;
            let (value, repeat) = match sym {
                0..=15 => (sym as u8, 1),
                16 => {
                    if i == 0 {
                        return Err("deflate: repeat with no previous length".to_string());
                    }
                    (lengths[i - 1], 3 + self.bits(2)? as usize)
                }
                17 => (0, 3 + self.bits(3)? as usize),
                18 => (0, 11 + self.bits(7)? as usize),
                other => return Err(format!("deflate: code-length symbol {other}")),
            };
            if i + repeat > lengths.len() {
                return Err("deflate: code lengths run past the table".to_string());
            }
            for _ in 0..repeat {
                lengths[i] = value;
                i += 1;
            }
        }
        let lit = Huffman::new(&lengths[..hlit])?;
        let dist = Huffman::new(&lengths[hlit..])?;
        Ok((lit, dist))
    }
}

struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Self, String> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        let mut offs = [0u16; 16];
        for len in 1..15 {
            offs[len + 1] = offs[len] + counts[len];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (sym, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[offs[l as usize] as usize] = sym as u16;
                offs[l as usize] += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    fn decode(&self, st: &mut State<'_>) -> Result<u16, String> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..=15 {
            code |= st.bits(1)? as i32;
            let count = self.counts[len] as i32;
            if code - first < count {
                let at = (index + (code - first)) as usize;
                return Ok(self.symbols[at]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err("deflate: no matching Huffman code".to_string())
    }
}

fn fixed_tables() -> (Huffman, Huffman) {
    let mut lit = [0u8; 288];
    for (sym, slot) in lit.iter_mut().enumerate() {
        *slot = match sym {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    (Huffman::new(&lit).expect("fixed literal table"), Huffman::new(&[5u8; 30]).expect("fixed distance table"))
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn inflate(z: &[u8]) -> Result<Vec<u8>, String> {
    if z.len() < 6 {
        return Err(format!("zlib stream is {} bytes", z.len()));
    }
    let (cmf, flg) = (z[0], z[1]);
    if cmf & 0x0f != 8 {
        return Err(format!("zlib: compression method {}", cmf & 0x0f));
    }
    if (cmf as u16 * 256 + flg as u16) % 31 != 0 {
        return Err("zlib: header check failed".to_string());
    }
    if flg & 0x20 != 0 {
        return Err("zlib: preset dictionary".to_string());
    }
    let mut st = State { data: z, pos: 2, bitbuf: 0, bitcnt: 0, out: Vec::new() };
    loop {
        let last = st.bits(1)?;
        let kind = st.bits(2)?;
        match kind {
            0 => st.stored()?,
            1 => {
                let (lit, dist) = fixed_tables();
                st.codes(&lit, &dist)?;
            }
            2 => {
                let (lit, dist) = st.dynamic()?;
                st.codes(&lit, &dist)?;
            }
            other => return Err(format!("deflate: block type {other}")),
        }
        if last == 1 {
            break;
        }
    }
    if z.len() < st.pos + 4 {
        return Err("zlib: stream ends before its checksum".to_string());
    }
    let want = be_u32(&z[st.pos..st.pos + 4]);
    let got = adler32(&st.out);
    if want != got {
        return Err(format!("zlib: checksum {got:08x}, expected {want:08x}"));
    }
    Ok(st.out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG with 0 CRCs — the reader does not check them, and building real
    /// ones would test CRC code that does not exist.
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out.extend_from_slice(&[0, 0, 0, 0]);
    }

    /// A `w`x`h` RGBA PNG whose single deflate block is stored uncompressed.
    fn png(w: u32, h: u32, color: u8, rows: &[u8]) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, color, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        let mut z = vec![0x78, 0x01];
        z.extend_from_slice(&[0x01]);
        z.extend_from_slice(&(rows.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(rows.len() as u16)).to_le_bytes());
        z.extend_from_slice(rows);
        z.extend_from_slice(&adler32(rows).to_be_bytes());
        chunk(&mut out, b"IDAT", &z);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn decodes_rgba_rows_in_order() {
        let rows = [
            0, 255, 0, 0, 255, 0, 255, 0, 255, //
            0, 0, 0, 0, 255, 255, 255, 255, 255,
        ];
        let img = decode(&png(2, 2, 6, &rows)).expect("decode");
        assert_eq!((img.width, img.height), (2, 2));
        assert_eq!(&img.rgba[0..4], &[255, 0, 0, 255]);
        assert_eq!(&img.rgba[4..8], &[0, 255, 0, 255]);
        assert_eq!(&img.rgba[8..12], &[0, 0, 0, 255]);
        assert_eq!(&img.rgba[12..16], &[255, 255, 255, 255]);
    }

    #[test]
    fn up_filter_uses_the_previous_row() {
        // Row 0 green, row 1 stored as a delta against it: Up, then Sub.
        let img = decode(&png(1, 2, 6, &[0, 10, 20, 30, 255, 2, 200, 0, 0, 0])).expect("decode");
        assert_eq!(&img.rgba[0..4], &[10, 20, 30, 255]);
        assert_eq!(&img.rgba[4..8], &[210, 20, 30, 255]);
    }

    #[test]
    fn rgb_expands_to_opaque_rgba() {
        let img = decode(&png(1, 1, 2, &[0, 9, 8, 7])).expect("decode");
        assert_eq!(img.rgba, vec![9, 8, 7, 255]);
    }

    #[test]
    fn refusals_name_what_is_unsupported() {
        assert!(decode(b"nope").unwrap_err().contains("signature"));
        let palette = png(1, 1, 3, &[0, 0]);
        assert!(decode(&palette).unwrap_err().contains("colour type 3"));
        assert!(decode(&png(1, 1, 6, &[0, 1, 2, 3])[..20]).is_err());
    }

    #[test]
    fn checksum_mismatch_is_reported() {
        let mut file = png(1, 1, 6, &[0, 1, 2, 3, 4]);
        // The adler32 closes the IDAT body: past it sit the IDAT CRC and the
        // 12-byte IEND chunk, so the last adler byte is 17 from the end.
        let last = file.len() - 17;
        file[last] ^= 0xff;
        assert!(decode(&file).unwrap_err().contains("checksum"));
    }

    #[test]
    fn bleed_fills_colour_under_transparency() {
        let mut img = Image {
            width: 3,
            height: 1,
            rgba: vec![0, 0, 0, 0, 10, 20, 30, 255, 0, 0, 0, 0],
        };
        img.bleed_transparent_rgb();
        assert_eq!(&img.rgba[0..4], &[10, 20, 30, 0]);
        assert_eq!(&img.rgba[8..12], &[10, 20, 30, 0]);
    }
}
