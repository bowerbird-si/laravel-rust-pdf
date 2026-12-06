//! Pure-Rust PNG and JPEG image decoding with memory budget enforcement.

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageReader};

use crate::error::{PdfError, Result};
use crate::resource::ResourceBudget;

/// Decoded raster image ready for PDF XObject embedding.
#[derive(Debug, Clone)]
pub(crate) struct DecodedImage {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) data: ImagePixelData,
}

/// Encoded representation stored in a PDF Image XObject.
#[derive(Debug, Clone)]
pub(crate) enum ImagePixelData {
    /// Raw JPEG stream (embedded directly with `/DCTDecode` and `/DeviceRGB`).
    JpegRgb(Vec<u8>),
    /// Raw JPEG grayscale stream (`/DCTDecode` and `/DeviceGray`).
    JpegGray(Vec<u8>),
    /// Uncompressed RGB bytes (24 bpp) plus optional 8-bit alpha mask (`/SMask`).
    Rgb { rgb: Vec<u8>, alpha: Option<Vec<u8>> },
}

/// Decodes PNG or JPEG bytes while charging aggregate decoded RGBA memory to `budget`.
pub(crate) fn decode_raster_image(bytes: &[u8], budget: &mut ResourceBudget) -> Result<DecodedImage> {
    budget.check_asset_size(bytes.len())?;

    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| PdfError::Render(format!("failed to sniff image format: {e}")))?;

    let format = reader
        .format()
        .ok_or_else(|| PdfError::Render("unsupported or unrecognized image format".to_owned()))?;

    match format {
        image::ImageFormat::Png | image::ImageFormat::Jpeg => {}
        other => {
            return Err(PdfError::Render(format!(
                "unsupported raster image format {other:?}; only PNG and JPEG are supported"
            )));
        }
    }

    let decoder = reader
        .into_decoder()
        .map_err(|e| PdfError::Render(format!("invalid image header: {e}")))?;
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err(PdfError::Render("image has zero width or height".to_owned()));
    }

    // Account for the native decoder output plus the RGBA conversion and split RGB/alpha buffers.
    budget.charge_decoded_image(
        width,
        height,
        usize::from(decoder.color_type().bytes_per_pixel()) + 8,
    )?;

    // Decode fully to validate image integrity (and extract RGB/Alpha for PNG)
    let img = DynamicImage::from_decoder(decoder)
        .map_err(|e| PdfError::Render(format!("failed to decode {format:?} image: {e}")))?;

    let data = if format == image::ImageFormat::Jpeg {
        match img.color() {
            image::ColorType::L8 => ImagePixelData::JpegGray(bytes.to_vec()),
            image::ColorType::Rgb8 => ImagePixelData::JpegRgb(bytes.to_vec()),
            _ => ImagePixelData::Rgb {
                rgb: img.to_rgb8().into_raw(),
                alpha: None,
            },
        }
    } else if img.color().has_alpha() {
        let rgba = img.to_rgba8();
        let pixel_count = (width as usize) * (height as usize);
        let mut rgb = Vec::with_capacity(pixel_count * 3);
        let mut alpha = Vec::with_capacity(pixel_count);
        let mut any_transparent = false;
        for px in rgba.pixels() {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
            alpha.push(px[3]);
            if px[3] != 255 {
                any_transparent = true;
            }
        }
        ImagePixelData::Rgb {
            rgb,
            alpha: any_transparent.then_some(alpha),
        }
    } else {
        ImagePixelData::Rgb {
            rgb: img.to_rgb8().into_raw(),
            alpha: None,
        }
    };

    Ok(DecodedImage { width, height, data })
}

#[cfg(test)]
mod tests {
    use image::{ExtendedColorType, ImageEncoder as _, codecs::png::PngEncoder};

    use super::*;
    use crate::options::ResourceLimits;

    #[test]
    fn sixteen_bit_rgba_charges_native_depth_and_conversion_buffers() -> Result<()> {
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes)
            .write_image(&[0; 32], 2, 2, ExtendedColorType::Rgba16)
            .map_err(|error| PdfError::Render(error.to_string()))?;
        let mut limits = ResourceLimits {
            max_decoded_image_bytes: 63,
            ..ResourceLimits::default()
        };
        let mut budget = ResourceBudget::new(limits.clone());
        assert!(matches!(
            decode_raster_image(&bytes, &mut budget),
            Err(PdfError::LimitExceeded(_))
        ));
        limits.max_decoded_image_bytes = 64;
        assert!(decode_raster_image(&bytes, &mut ResourceBudget::new(limits)).is_ok());
        Ok(())
    }
}
