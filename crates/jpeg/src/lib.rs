//! JPEG decoding for covers, through the system's libjpeg-turbo (TurboJPEG 2.x API).
//!
//! libjpeg-turbo has SSE2 IDCT and colour conversion for 32-bit x86, so it beats the pure-Rust
//! decoders on the BM5's C7 (about 17 ms against 24 ms for a 512 px cover). It also decodes
//! straight to RGBA, which is what the renderer takes, and can scale by 1/2, 1/4 or 1/8 inside
//! the IDCT, which makes a large cover much cheaper when a small one is wanted.

use std::ffi::CStr;

use turbojpeg_sys as tj;

/// Pixel layout of a decoded image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// 3 bytes per pixel.
    Rgb,
    /// 4 bytes per pixel, alpha 255.
    Rgba,
}

impl Format {
    pub fn bytes(self) -> usize {
        match self {
            Format::Rgb => 3,
            Format::Rgba => 4,
        }
    }

    fn tjpf(self) -> libc::c_int {
        (match self {
            Format::Rgb => tj::TJPF_TJPF_RGB,
            Format::Rgba => tj::TJPF_TJPF_RGBA,
        }) as libc::c_int
    }
}

/// A decoded image, rows top to bottom with no padding.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub format: Format,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image({}x{} {:?})", self.width, self.height, self.format)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error(pub String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "JPEG: {}", self.0)
    }
}

impl std::error::Error for Error {}

/// One TurboJPEG decompressor handle.
struct Handle(tj::tjhandle);

impl Handle {
    fn new() -> Result<Handle, Error> {
        // SAFETY: no arguments; a null return is checked.
        let h = unsafe { tj::tjInitDecompress() };
        if h.is_null() {
            return Err(Error("cannot create a decompressor".into()));
        }
        Ok(Handle(h))
    }

    fn error(&self) -> Error {
        // SAFETY: the handle is live; TurboJPEG returns a NUL-terminated string it owns.
        let msg = unsafe { CStr::from_ptr(tj::tjGetErrorStr2(self.0)) };
        Error(msg.to_string_lossy().into_owned())
    }

    fn is_warning(&self) -> bool {
        // SAFETY: the handle is live.
        unsafe { tj::tjGetErrorCode(self.0) == tj::TJERR_TJERR_WARNING as libc::c_int }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: created by tjInitDecompress and destroyed once.
        unsafe { tj::tjDestroy(self.0) };
    }
}

/// The image's size, from its header alone.
pub fn dimensions(jpeg: &[u8]) -> Result<(u32, u32), Error> {
    let h = Handle::new()?;
    header(&h, jpeg)
}

fn header(h: &Handle, jpeg: &[u8]) -> Result<(u32, u32), Error> {
    let (mut w, mut ht, mut subsamp, mut cs) = (0, 0, 0, 0);
    // SAFETY: the buffer and its length come from one slice; the outputs are locals.
    let r = unsafe {
        tj::tjDecompressHeader3(h.0, jpeg.as_ptr(), jpeg.len() as libc::c_ulong, &mut w, &mut ht, &mut subsamp, &mut cs)
    };
    if r != 0 {
        return Err(h.error());
    }
    if w <= 0 || ht <= 0 {
        return Err(Error("no dimensions".into()));
    }
    Ok((w as u32, ht as u32))
}

/// Decode `jpeg` at full size.
pub fn decode(jpeg: &[u8], format: Format) -> Result<Image, Error> {
    decode_at_least(jpeg, format, u32::MAX)
}

/// Decode `jpeg`, scaled down in the IDCT by the smallest of 1/2, 1/4 or 1/8 that still leaves
/// both sides at least `min_side` pixels (full size if none does). For a 1000 px cover wanted at
/// 512 px or less this decodes at 500 px, which is far cheaper than decoding and resizing.
pub fn decode_at_least(jpeg: &[u8], format: Format, min_side: u32) -> Result<Image, Error> {
    let h = Handle::new()?;
    let (w, ht) = header(&h, jpeg)?;
    let denom = [8u32, 4, 2].into_iter().find(|d| scaled(w, *d) >= min_side && scaled(ht, *d) >= min_side).unwrap_or(1);
    let (sw, sh) = (scaled(w, denom), scaled(ht, denom));
    let pitch = sw as usize * format.bytes();
    let mut data = vec![0u8; pitch * sh as usize];
    // SAFETY: `data` holds `sh` rows of `pitch` bytes. Asked for exactly the 1/denom size,
    // TurboJPEG picks that scaling factor (the largest whose result fits) and writes no more.
    let r = unsafe {
        tj::tjDecompress2(
            h.0,
            jpeg.as_ptr(),
            jpeg.len() as libc::c_ulong,
            data.as_mut_ptr(),
            sw as libc::c_int,
            pitch as libc::c_int,
            sh as libc::c_int,
            format.tjpf(),
            0,
        )
    };
    // A warning (a corrupt but decodable stream, e.g. extraneous bytes before a marker) still
    // leaves a whole image; keep it, as the pure-Rust decoder did.
    if r != 0 && !h.is_warning() {
        return Err(h.error());
    }
    Ok(Image { width: sw, height: sh, format, data })
}

/// A side scaled by 1/denom, rounded up as libjpeg does (TJSCALED).
fn scaled(side: u32, denom: u32) -> u32 {
    side.div_ceil(denom)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 16x8: the left half red, the right half blue (baseline, 4:4:4, quality 95).
    const RED_BLUE: &[u8] = include_bytes!("../tests/red-blue-16x8.jpg");

    #[test]
    fn decodes_rgb_and_rgba() {
        assert_eq!(dimensions(RED_BLUE), Ok((16, 8)));
        let rgb = decode(RED_BLUE, Format::Rgb).unwrap();
        assert_eq!((rgb.width, rgb.height, rgb.data.len()), (16, 8, 16 * 8 * 3));
        let left = &rgb.data[(4 * 16 + 2) * 3..][..3];
        let right = &rgb.data[(4 * 16 + 13) * 3..][..3];
        assert!(left[0] > 200 && left[2] < 60, "{left:?}");
        assert!(right[2] > 200 && right[0] < 60, "{right:?}");
        let rgba = decode(RED_BLUE, Format::Rgba).unwrap();
        assert_eq!(rgba.data.len(), 16 * 8 * 4);
        assert!(rgba.data.chunks_exact(4).all(|p| p[3] == 255));
        for (a, b) in rgba.data.chunks_exact(4).zip(rgb.data.chunks_exact(3)) {
            assert_eq!(&a[..3], b);
        }
    }

    #[test]
    fn scales_in_the_idct() {
        assert_eq!(decode_at_least(RED_BLUE, Format::Rgb, 4).unwrap().width, 8);
        assert_eq!(decode_at_least(RED_BLUE, Format::Rgb, 2).unwrap().width, 4);
        let s = decode_at_least(RED_BLUE, Format::Rgb, 1).unwrap();
        assert_eq!((s.width, s.height, s.data.len()), (2, 1, 6));
        assert_eq!(decode_at_least(RED_BLUE, Format::Rgb, 9).unwrap().width, 16);
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode(&[], Format::Rgb).is_err());
        assert!(decode(&[0xff, 0xd8, 0xff, 0x00], Format::Rgb).is_err());
        assert!(decode(b"GIF89a", Format::Rgba).is_err());
    }
}
