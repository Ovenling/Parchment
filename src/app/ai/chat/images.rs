//! Prepare local images on a worker before attaching them to the conversation.
use super::super::context::{MAX_IMAGE_BYTES, MAX_IMAGE_EDGE as EDGE, MAX_IMAGES, image_bytes};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::ColorImage;
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
    metadata::Orientation,
};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

const MAX_FILE: u64 = 32 * 1024 * 1024;
const MAX_SIDE: u32 = 16_384;
const MAX_PIXELS: u64 = 32 * 1024 * 1024;
const PREVIEW: u32 = 144;

pub(super) fn dropped(paths: Vec<PathBuf>) -> Result<Vec<String>> {
    ensure!(
        (1..=MAX_IMAGES).contains(&paths.len()),
        "Attach up to {MAX_IMAGES} images per message."
    );
    paths
        .iter()
        .map(|path| {
            read(path).with_context(|| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                format!("Couldn’t attach “{name}”")
            })
        })
        .collect()
}

fn read(path: &Path) -> Result<String> {
    let info = path.metadata()?;
    ensure!(info.is_file(), "Choose a local image file.");
    ensure!(info.len() <= MAX_FILE, "Choose an image up to 32 MiB.");
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_FILE,
        "Choose an image up to 32 MiB."
    );
    let format = image::guess_format(&bytes).context("Choose an image file.")?;
    let (image, orientation) = decode(&bytes, format, MAX_SIDE)?;
    // Fully decode before forwarding an original, even if the header fits.
    if matches!(format, ImageFormat::Png | ImageFormat::Jpeg)
        && bytes.len() <= MAX_IMAGE_BYTES
        && image.width().max(image.height()) <= EDGE
        && orientation == Orientation::NoTransforms
    {
        return Ok(data_url(format, &bytes));
    }
    encode(image, orientation, format == ImageFormat::Jpeg)
}

fn decode(bytes: &[u8], format: ImageFormat, max_side: u32) -> Result<(DynamicImage, Orientation)> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(MAX_PIXELS * 4);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    ensure!(
        width > 0
            && height > 0
            && width.max(height) <= max_side
            && u64::from(width) * u64::from(height) <= MAX_PIXELS
            && decoder.total_bytes() <= MAX_PIXELS * 4,
        "Image dimensions are too large or invalid."
    );
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    Ok((DynamicImage::from_decoder(decoder)?, orientation))
}

pub(super) fn pasted(image: &ColorImage) -> Result<String> {
    let [width, height] = image.size;
    ensure!(
        width > 0
            && height > 0
            && width.max(height) <= MAX_SIDE as usize
            && width * height == image.pixels.len()
            && image.pixels.len() <= MAX_PIXELS as usize,
        "Clipboard image is too large or invalid."
    );
    let pixels = image
        .pixels
        .iter()
        .flat_map(|p| p.to_srgba_unmultiplied())
        .collect();
    let rgba = RgbaImage::from_raw(width as u32, height as u32, pixels)
        .context("Invalid clipboard image.")?;
    encode(rgba.into(), Orientation::NoTransforms, false)
}

fn data_url(format: ImageFormat, bytes: &[u8]) -> String {
    let mut url = format!("data:{};base64,", format.to_mime_type());
    STANDARD.encode_string(bytes, &mut url);
    url
}

fn fit(image: DynamicImage, edge: u32) -> DynamicImage {
    if image.width().max(image.height()) > edge {
        image.thumbnail(edge, edge)
    } else {
        image
    }
}

fn encode(image: DynamicImage, orientation: Orientation, mut jpeg: bool) -> Result<String> {
    // Orient after downsizing to avoid rotating a full camera frame in memory.
    let mut image = fit(image, EDGE);
    image.apply_orientation(orientation);
    loop {
        let mut bytes = Vec::new();
        let format = if jpeg {
            image.write_with_encoder(JpegEncoder::new_with_quality(&mut bytes, 88))?;
            ImageFormat::Jpeg
        } else {
            image.write_with_encoder(PngEncoder::new(&mut bytes))?;
            ImageFormat::Png
        };
        if bytes.len() <= MAX_IMAGE_BYTES {
            return Ok(data_url(format, &bytes));
        }
        // Keep screenshots lossless when possible. Large opaque photos can
        // switch to JPEG before sacrificing detail. Transparency stays PNG.
        if !jpeg
            && (!image.color().has_alpha()
                || image::GenericImageView::pixels(&image).all(|(_, _, p)| p[3] == 255))
        {
            jpeg = true;
        } else {
            let edge = image.width().max(image.height()) * 3 / 4;
            ensure!(edge > 0, "Couldn’t fit this image into 2 MiB.");
            image = fit(image, edge);
        }
    }
}

pub(super) fn thumbnail(data_url: &str) -> Result<ColorImage> {
    display(data_url, PREVIEW)
}

pub(super) fn full_size(data_url: &str) -> Result<ColorImage> {
    display(data_url, EDGE)
}

fn display(data_url: &str, edge: u32) -> Result<ColorImage> {
    let (format, bytes) = image_bytes(data_url)?;
    let (decoded, orientation) = decode(&bytes, format, EDGE)?;
    let mut preview = fit(decoded, edge);
    preview.apply_orientation(orientation);
    Ok(crate::images::color_image(preview))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn clipboard_preserves_alpha_and_checks_the_pixel_count() -> Result<()> {
        let pixels = [255, 0, 0, 128, 10, 20, 30, 255];
        let mut image = ColorImage::from_rgba_unmultiplied([2, 1], &pixels);
        let url = pasted(&image)?;
        let (format, bytes) = image_bytes(&url)?;
        assert_eq!(format, ImageFormat::Png);
        assert_eq!(
            image::load_from_memory(&bytes)?.into_rgba8().as_raw(),
            &pixels
        );
        assert_eq!(thumbnail(&url)?, image);
        for invalid in [[0, 1], [2, 2], [usize::MAX, 2]] {
            image.size = invalid;
            assert!(pasted(&image).is_err());
        }
        Ok(())
    }

    #[test]
    fn drops_keep_originals_in_order_and_resize_other_formats() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let png = dir.path().join("screen.png");
        let jpeg = dir.path().join("photo.jpg");
        let webp = dir.path().join("wide.webp");
        image::RgbImage::new(8, 4).save(&png)?;
        image::RgbImage::new(12, 6).save(&jpeg)?;
        RgbaImage::from_pixel(3072, 64, image::Rgba([255, 0, 0, 64])).save(&webp)?;
        let urls = dropped(vec![jpeg.clone(), png.clone(), webp])?;
        assert_eq!(image_bytes(&urls[0])?, (ImageFormat::Jpeg, fs::read(jpeg)?));
        assert_eq!(image_bytes(&urls[1])?, (ImageFormat::Png, fs::read(png)?));
        let (format, bytes) = image_bytes(&urls[2])?;
        assert_eq!(format, ImageFormat::Png);
        let decoded = image::load_from_memory(&bytes)?.into_rgba8();
        assert_eq!(decoded.dimensions(), (1536, 32));
        assert_eq!(decoded.get_pixel(0, 0)[3], 64);
        assert_eq!(thumbnail(&urls[2])?.size, [144, 3]);
        assert_eq!(full_size(&urls[2])?.size, [1536, 32]);
        Ok(())
    }

    #[test]
    fn noisy_transparent_images_fit_the_byte_budget_without_losing_alpha() -> Result<()> {
        // Incompressible pixels exceed the budget even below the dimension cap.
        let mut image = RgbaImage::new(768, 720);
        let mut state = 1u32;
        for pixel in image.pixels_mut() {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *pixel = image::Rgba(state.to_le_bytes());
        }
        let url = encode(image.into(), Orientation::NoTransforms, false)?;
        let (format, bytes) = image_bytes(&url)?;
        assert!(bytes.len() <= MAX_IMAGE_BYTES);
        assert_eq!(format, ImageFormat::Png);
        let decoded = image::load_from_memory(&bytes)?.into_rgba8();
        assert!(decoded.width() < 768);
        assert!(decoded.pixels().any(|p| p[3] < 255));
        Ok(())
    }

    #[test]
    fn rejects_invalid_files_oversized_batches_and_remote_previews() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("broken.png");
        fs::write(&path, b"\x89PNG\r\n\x1a\n")?;
        assert!(dropped(vec![path.clone()]).is_err());
        File::create(&path)?.set_len(MAX_FILE + 1)?;
        assert!(dropped(vec![path.clone()]).is_err());
        image::RgbImage::new(1, 1).save(&path)?;
        assert!(dropped(vec![path; MAX_IMAGES + 1]).is_err());
        assert!(thumbnail("https://example.org/photo.jpg").is_err());
        Ok(())
    }
}
