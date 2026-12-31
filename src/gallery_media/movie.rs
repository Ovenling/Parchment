//! Linux video previews use a seekable, anonymous file descriptor. No
//! user-controlled path, URL, playlist, output file or audio device is opened.
use anyhow::{Context, Result, ensure};
use eframe::egui::ColorImage;
use std::{
    io::{BufRead, BufReader, Read, Seek, Write},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

const FPS: u32 = 20;
pub(crate) const DELAY: Duration = Duration::from_millis(1000 / FPS as u64);

// FFmpeg writes P6 with a small fixed header. Bound every allocation even
// for malformed inputs or an unexpectedly configured executable.
fn next_frame(reader: &mut impl BufRead) -> Result<Option<ColorImage>> {
    let mut header = String::new();
    if reader.take(8).read_line(&mut header)? == 0 {
        return Ok(None);
    }
    ensure!(header == "P6\n", "Invalid preview image");
    header.clear();
    reader.take(24).read_line(&mut header)?;
    let (x, y) = header
        .trim()
        .split_once(' ')
        .context("Missing image dimensions")?;
    let (x, y) = (x.parse::<usize>()?, y.parse::<usize>()?);
    ensure!(
        (1..=1280).contains(&x) && (1..=1280).contains(&y),
        "Invalid image dimensions"
    );
    header.clear();
    reader.take(8).read_line(&mut header)?;
    ensure!(header == "255\n", "Invalid color depth");
    let mut data = vec![0; x * y * 3];
    reader.read_exact(&mut data)?;
    Ok(Some(ColorImage::from_rgb([x, y], &data)))
}

pub(crate) fn decode(
    bytes: &[u8],
    demuxer: &str,
    poster: bool,
    mut show: impl FnMut(ColorImage) -> bool,
) -> Result<()> {
    ensure!(matches!(demuxer, "mov" | "matroska"), "Unsupported video");
    let mut input = tempfile::tempfile()?;
    input.write_all(bytes)?;
    input.rewind()?;
    let mut command = Command::new("ffmpeg");
    command.args([
        "-v",
        "error",
        "-nostdin",
        "-protocol_whitelist",
        "fd,pipe",
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-max_alloc",
        "134217728",
        "-f",
        demuxer,
        "-fd",
        "0",
        "-i",
        "fd:",
        "-map",
        "0:v:0",
        "-an",
        "-sn",
        "-dn",
    ]);
    if poster {
        command.args([
            "-frames:v",
            "1",
            "-vf",
            "scale=480:360:force_original_aspect_ratio=decrease",
        ]);
    } else {
        command.args([
            "-vf",
            &format!("fps={FPS},scale=1280:960:force_original_aspect_ratio=decrease"),
        ]);
    }
    let mut child = command
        .args(["-c:v", "ppm", "-f", "image2pipe", "pipe:1"])
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("FFmpeg is unavailable")?;
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        loop {
            let result = next_frame(&mut output);
            let finished = !matches!(result, Ok(Some(_)));
            if tx.send(result).is_err() || finished {
                break;
            }
        }
    });
    let result = (|| {
        let mut any = false;
        while let Some(image) = rx
            .recv_timeout(Duration::from_secs(10))
            .context("Video preview timed out")??
        {
            any = true;
            if !show(image) || poster {
                break;
            }
        }
        ensure!(any, "Could not decode this video");
        Ok(())
    })();
    drop(rx);
    let _ = child.kill();
    let _ = child.wait();
    let _ = reader.join();
    result
}

pub(crate) fn poster(bytes: &[u8], demuxer: &str) -> Result<ColorImage> {
    let mut frame = None;
    decode(bytes, demuxer, true, |value| {
        frame = Some(value);
        false
    })?;
    frame.context("Missing video frame")
}

#[cfg(test)]
pub(crate) fn write_sample(path: &std::path::Path) -> Result<bool> {
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        return Ok(false);
    }
    let result = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=duration=0.4:size=96x64:rate=10",
            "-an",
            "-c:v",
            "mpeg4",
        ])
        .arg(path)
        .status()?;
    ensure!(result.success(), "Could not create sample MP4");
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn video_decoder_bounds_output_and_rejects_truncation() {
        assert!(next_frame(&mut &b"P6\n999999 32\n255\n"[..]).is_err());
        assert!(next_frame(&mut &b"P6\n32 32\n255\n"[..]).is_err());
        assert_eq!(
            next_frame(&mut &b"P6\n1 1\n255\nxyz"[..])
                .unwrap()
                .unwrap()
                .size,
            [1, 1]
        );
    }
    #[test]
    fn preview_decodes_real_local_frames_when_ffmpeg_is_available() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("sample.mp4");
        if !write_sample(&path)? {
            return Ok(());
        }
        let bytes = std::fs::read(path)?;
        assert!(matches!(
            super::super::validate("sample.mp4", &bytes)?,
            super::super::Format::Video("mov")
        ));
        let preview = poster(&bytes, "mov")?;
        assert_eq!(preview.size, [480, 320]);
        let mut count = 0;
        decode(&bytes, "mov", false, |_| {
            count += 1;
            count < 3
        })?;
        assert_eq!(count, 3);
        Ok(())
    }
}
