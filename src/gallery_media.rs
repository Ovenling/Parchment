//! Galleries store the original attachment for every item. Detect media from
//! the bytes rather than trusting MIME metadata supplied by a file chooser.
#[cfg(target_os = "linux")]
pub(crate) mod movie;
use crate::model::Attachment;
use anyhow::{Context, Result, ensure};
use image::{AnimationDecoder, ImageDecoder, ImageFormat, Limits};
use std::io::Cursor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Still,
    Animation(&'static str),
    Video(&'static str),
}

// Only a real acTL chunk before image data denotes APNG. PNG text or
// profiles can contain either marker and may extend beyond the saved header.
fn animated_png(bytes: &[u8]) -> Option<bool> {
    let Some(mut chunks) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") else {
        return Some(false);
    };
    loop {
        match chunks.get(4..8)? {
            b"acTL" => return Some(true),
            b"IDAT" | b"IEND" => return Some(false),
            _ => {
                let len = u32::from_be_bytes(chunks[..4].try_into().ok()?) as usize;
                chunks = chunks.get(len.checked_add(12)?..)?;
            }
        }
    }
}

impl Format {
    pub fn of(file: &Attachment) -> Self {
        let Ok(header) = file.bytes.header() else {
            return Self::Still;
        };
        if header.len() < file.bytes.len()
            && animated_png(header).is_none()
            && let Ok(bytes) = file.bytes.load()
        {
            return Self::detect(&file.name, &bytes);
        }
        Self::detect(&file.name, header)
    }

    pub fn detect(name: &str, bytes: &[u8]) -> Self {
        if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            return Self::Animation("GIF");
        }
        if animated_png(bytes) == Some(true) {
            return Self::Animation("APNG");
        }
        if bytes.get(8..16) == Some(b"WEBPVP8X")
            && bytes.get(20).is_some_and(|flags| flags & 2 != 0)
        {
            return Self::Animation("WebP");
        }
        // Only media extensions are handed to the system video player.
        let Some((_, ext)) = name.rsplit_once('.') else {
            return Self::Still;
        };
        match ext.to_ascii_lowercase().as_str() {
            "mp4" | "mov" if bytes.len() >= 16 && bytes.get(4..8) == Some(b"ftyp") => {
                Self::Video("mov")
            }
            "webm" | "mkv"
                if bytes.starts_with(b"\x1a\x45\xdf\xa3")
                    && (bytes.windows(4).take(512).any(|w| w == b"webm")
                        || bytes.windows(8).take(512).any(|w| w == b"matroska")) =>
            {
                Self::Video("matroska")
            }
            _ => Self::Still,
        }
    }
}

pub(crate) fn validate(name: &str, bytes: &[u8]) -> Result<Format> {
    let format = Format::detect(name, bytes);
    match format {
        Format::Video("mov") => {
            // A video track and a media data box distinguish a movie from an
            // audio-only file or a truncated container with a plausible name.
            let mut rest = bytes;
            let mut data = false;
            let mut video = false;
            while rest.len() >= 8 {
                let size = u32::from_be_bytes(rest[..4].try_into()?) as usize;
                let (start, len) = match size {
                    0 => (8, rest.len()),
                    1 => (
                        16,
                        usize::try_from(u64::from_be_bytes(
                            rest.get(8..16).context("Incomplete movie")?.try_into()?,
                        ))?,
                    ),
                    n => (8, n),
                };
                ensure!(len >= start && len <= rest.len(), "Incomplete movie");
                match &rest[4..8] {
                    b"moov" => video |= rest[start..len].windows(4).any(|v| v == b"vide"),
                    b"mdat" => data |= len > start,
                    _ => {}
                }
                rest = &rest[len..];
            }
            ensure!(
                data && video,
                "Choose an MP4 or MOV file with a video track"
            );
        }
        Format::Video(_) => {
            ensure!(
                bytes.windows(4).any(|v| v == b"\x1f\x43\xb6\x75")
                    && bytes.windows(2).any(|v| v == b"V_"),
                "Choose a WebM or MKV file with a video track"
            );
        }
        Format::Animation(_) => {
            frames(bytes)?
                .next()
                .context("The animation has no frames")??;
        }
        Format::Still => {
            crate::images::decode(bytes, 16384)
                .context("Choose an image, GIF, MP4, MOV, WebM or MKV video")?;
        }
    }
    Ok(format)
}

fn limit<D: ImageDecoder>(mut decoder: D) -> Result<D> {
    let (width, height) = decoder.dimensions();
    ensure!(
        width > 0
            && height > 0
            && width <= 16384
            && height <= 16384
            && u64::from(width) * u64::from(height) <= 16 * 1024 * 1024,
        "Animation exceeds 16 megapixels"
    );
    let mut limits = Limits::default();
    limits.max_alloc = Some(192 << 20);
    decoder.set_limits(limits)?;
    Ok(decoder)
}

pub(crate) fn frames(bytes: &[u8]) -> Result<image::Frames<'_>> {
    use image::codecs::{gif::GifDecoder, png::PngDecoder, webp::WebPDecoder};
    let input = Cursor::new(bytes);
    Ok(match image::guess_format(bytes)? {
        ImageFormat::Gif => limit(GifDecoder::new(input)?)?.into_frames(),
        ImageFormat::WebP => limit(WebPDecoder::new(input)?)?.into_frames(),
        ImageFormat::Png => limit(PngDecoder::new(input)?)?.apng()?.into_frames(),
        _ => anyhow::bail!("Unsupported animation"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_animation_detection_obeys_chunk_boundaries_including_large_metadata() {
        fn png_with_metadata(metadata: &[u8], tag: &[u8]) -> Attachment {
            let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
            data.extend_from_slice(&(metadata.len() as u32).to_be_bytes());
            data.extend_from_slice(b"tEXt");
            data.extend_from_slice(metadata);
            data.extend_from_slice(&[0; 8]); // CRC and the next chunk length
            data.extend_from_slice(tag);
            Attachment {
                name: "frames.png".into(),
                bytes: data.into(),
            }
        }
        let still = png_with_metadata(b"Description\0acTL inside a comment", b"IDAT");
        assert_eq!(Format::of(&still), Format::Still);
        let anim = png_with_metadata(&[0; 2048], b"acTL");
        assert_eq!(Format::of(&anim), Format::Animation("APNG"));
    }
    #[test]
    fn detects_only_supported_movies_and_rejects_partial_containers() {
        let mut movie = b"\x00\x00\x00\x10ftypisom\0\0\0\0".to_vec();
        assert!(validate("empty.mp4", &movie).is_err());
        movie.extend_from_slice(b"\x00\x00\x00\x0cmoovvide\x00\x00\x00\x0amdatxx");
        assert_eq!(validate("clip.MP4", &movie).unwrap(), Format::Video("mov"));
        assert!(validate("script.desktop", &movie).is_err());
        assert!(validate("short.mov", &movie[..movie.len() - 1]).is_err());
        assert!(validate("clip.webm", b"\x1a\x45\xdf\xa3webm").is_err());
    }
}
