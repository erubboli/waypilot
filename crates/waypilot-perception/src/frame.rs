use crate::CaptureError;

/// Tightly packed RGB24. Keep the PPM prefix when present to avoid copying pixels.
pub struct Frame {
    size: (u32, u32),
    storage: Vec<u8>,
    offset: usize,
}

fn byte_len(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 {
        return None;
    }
    (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(3)
}

impl Frame {
    pub fn rgb(width: u32, height: u32, storage: Vec<u8>) -> Result<Self, CaptureError> {
        if byte_len(width, height) != Some(storage.len()) {
            return Err(CaptureError::InvalidFrame);
        }
        Ok(Self {
            size: (width, height),
            storage,
            offset: 0,
        })
    }

    pub(crate) fn ppm(storage: Vec<u8>) -> Result<Self, CaptureError> {
        let (w, h, pixels) = parse_ppm_p6(&storage).ok_or(CaptureError::InvalidFrame)?;
        let offset = storage.len() - pixels.len();
        Ok(Self {
            size: (w, h),
            storage,
            offset,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }
    pub fn pixels(&self) -> &[u8] {
        &self.storage[self.offset..]
    }
}

pub fn parse_ppm_p6(bytes: &[u8]) -> Option<(u32, u32, &[u8])> {
    let mut rest = bytes.strip_prefix(b"P6")?;
    let mut header = [0u32; 3];
    for field in &mut header {
        if !rest.first()?.is_ascii_whitespace() {
            return None;
        }
        rest = rest.trim_ascii_start();
        while rest.starts_with(b"#") {
            let newline = rest.iter().position(|b| *b == b'\n')?;
            rest = rest[newline..].trim_ascii_start();
        }
        let n = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        *field = std::str::from_utf8(&rest[..n]).ok()?.parse().ok()?;
        rest = &rest[n..];
    }
    let [w, h, max] = header;
    if max != 255 || !rest.first()?.is_ascii_whitespace() {
        return None;
    }
    // Consume exactly one separator: the first channel may itself be whitespace.
    let pixels = &rest[1..];
    (byte_len(w, h)? == pixels.len()).then_some((w, h, pixels))
}
