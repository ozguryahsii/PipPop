//! Photo preparation: strip metadata, fix rotation, downscale.
//!
//! Phone photos carry EXIF metadata: GPS coordinates, camera serial number,
//! time taken. Sending them as-is would quietly de-anonymise the sender. We
//! decode the pixels and re-encode a fresh JPEG, which carries none of that.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};

use crate::error::{Error, Result};

/// Longest side of a sent photo, in pixels.
pub const MAX_PHOTO_DIMENSION: u32 = 2048;
pub const THUMBNAIL_DIMENSION: u32 = 160;
const PHOTO_QUALITY: u8 = 82;
const THUMBNAIL_QUALITY: u8 = 55;

pub struct PreparedPhoto {
    /// Clean JPEG, safe to send.
    pub jpeg: Vec<u8>,
    /// Tiny JPEG preview that travels inside the encrypted manifest.
    pub thumbnail: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| Error::Image)?;
    // Guard against "decompression bombs": tiny files that expand to
    // gigabytes of pixels.
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| Error::Image)?;
    let orientation = decoder.orientation().map_err(|_| Error::Image)?;
    let mut img = DynamicImage::from_decoder(decoder).map_err(|_| Error::Image)?;
    img.apply_orientation(orientation);
    Ok(img)
}

fn encode_jpeg(img: &DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let rgb = DynamicImage::ImageRgb8(img.to_rgb8());
    let mut out = Vec::new();
    rgb.write_with_encoder(JpegEncoder::new_with_quality(&mut out, quality))
        .map_err(|_| Error::Image)?;
    Ok(out)
}

pub fn prepare_photo(bytes: &[u8]) -> Result<PreparedPhoto> {
    let img = decode(bytes)?;
    let img = if img.width() > MAX_PHOTO_DIMENSION || img.height() > MAX_PHOTO_DIMENSION {
        img.resize(
            MAX_PHOTO_DIMENSION,
            MAX_PHOTO_DIMENSION,
            FilterType::Lanczos3,
        )
    } else {
        img
    };
    let thumb = img.resize(
        THUMBNAIL_DIMENSION,
        THUMBNAIL_DIMENSION,
        FilterType::Triangle,
    );
    Ok(PreparedPhoto {
        jpeg: encode_jpeg(&img, PHOTO_QUALITY)?,
        thumbnail: encode_jpeg(&thumb, THUMBNAIL_QUALITY)?,
        width: img.width(),
        height: img.height(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn jpeg_with_exif() -> Vec<u8> {
        let img = DynamicImage::ImageRgb8(RgbImage::from_fn(3000, 1000, |x, _| {
            Rgb([(x % 255) as u8, 80, 160])
        }));
        let plain = encode_jpeg(&img, 90).unwrap();
        // Splice a fake APP1/EXIF segment containing a "GPS" marker right
        // after the SOI marker, like a phone camera would.
        let payload = b"Exif\0\0GPSLatitude=41.0082;GPSLongitude=28.9784";
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
        out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(payload);
        out.extend_from_slice(&plain[2..]);
        out
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn strips_metadata_and_downscales() {
        let input = jpeg_with_exif();
        assert!(contains(&input, b"GPSLatitude"));
        let out = prepare_photo(&input).unwrap();
        assert!(!contains(&out.jpeg, b"GPSLatitude"));
        assert!(!contains(&out.jpeg, b"Exif"));
        assert_eq!((out.width, out.height), (2048, 683));
        assert!(out.thumbnail.len() < out.jpeg.len());
    }

    #[test]
    fn rejects_garbage() {
        assert!(prepare_photo(b"definitely not an image").is_err());
    }
}
