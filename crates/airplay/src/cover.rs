//! Cover art from the metadata pipe (`ssnc PICT`), made ready for the panel: decoded and cropped
//! to a centred square. Senders send JPEG (Music Assistant: ~100 kB, 600x600 or so; iOS likewise);
//! PNG is recognised but not decoded.
//!
//! Decoding a 600x600 JPEG and scaling it takes tens of milliseconds on the BM5's C7, so the
//! caller runs this off the core task. libjpeg-turbo decodes straight to the renderer's RGBA,
//! and decodes a cover of twice the wanted size or more at 1/2 (1/4...) size in the IDCT.

use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

/// An RGBA image, 4 bytes per pixel (alpha 255), rows top to bottom.
#[derive(Clone, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl std::fmt::Debug for Rgba {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Rgba({}x{})", self.width, self.height)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Empty,
    Png,
    Unknown,
    Decode(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Empty => write!(f, "no cover art"),
            Error::Png => write!(f, "PNG cover art is not supported yet"),
            Error::Unknown => write!(f, "cover art in an unknown format"),
            Error::Decode(e) => write!(f, "cover art: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// Decode `bytes`, crop the middle square out of a non-square cover, and scale it to `size`.
pub fn decode_square(bytes: &[u8], size: u32) -> Result<Rgba, Error> {
    match bytes {
        [] => return Err(Error::Empty),
        [0xff, 0xd8, ..] => {}
        [0x89, b'P', b'N', b'G', ..] => return Err(Error::Png),
        _ => return Err(Error::Unknown),
    }
    let img = jpeg::decode_at_least(bytes, jpeg::Format::Rgba, size).map_err(|e| Error::Decode(e.0))?;
    if img.width == size && img.height == size {
        return Ok(Rgba { width: size, height: size, data: img.data });
    }
    let src = Image::from_vec_u8(img.width, img.height, img.data, PixelType::U8x4).map_err(|e| Error::Decode(e.to_string()))?;
    let mut dst = Image::new(size, size, PixelType::U8x4);
    // Opaque: no premultiplying by alpha.
    let opts = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom))
        .fit_into_destination(Some((0.5, 0.5)))
        .use_alpha(false);
    Resizer::new().resize(&src, &mut dst, &opts).map_err(|e| Error::Decode(e.to_string()))?;
    Ok(Rgba { width: size, height: size, data: dst.into_vec() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_what_it_cannot_decode() {
        assert_eq!(decode_square(&[], 10), Err(Error::Empty));
        assert_eq!(decode_square(b"\x89PNG\r\n", 10), Err(Error::Png));
        assert_eq!(decode_square(b"GIF89a", 10), Err(Error::Unknown));
        assert!(matches!(decode_square(&[0xff, 0xd8, 0xff, 0x00], 10), Err(Error::Decode(_))));
    }
}
