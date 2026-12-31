//! All platforms embed compact search indexes and independently decodable Lucide PNGs.
//! Generate these from the same source catalogs used by the desktop editor.
use flate2::{Compression, write::ZlibEncoder};
use std::{
    env, fs,
    io::{Cursor, Write},
    path::PathBuf,
};

#[path = "src/windows_resources.rs"]
mod windows_resources;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    windows_resources::compile("packaging/windows")?;
    println!("cargo:rerun-if-changed=assets/icon-catalog");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let catalog = PathBuf::from("assets/icon-catalog");
    let lucide = fs::read(catalog.join("lucide.bin"))?;
    let mut rest = lucide.as_slice();
    let mut packed = Vec::new();
    let mut index = String::new();
    for row in fs::read_to_string(catalog.join("lucide.tsv"))?.lines() {
        let (fields, size) = row.rsplit_once('\t').ok_or("Invalid Lucide row")?;
        let (png, remaining) = rest.split_at(size.parse()?);
        rest = remaining;
        let compact = compact_png(png)?;
        let bytes = if compact.len() < png.len() {
            &compact[..]
        } else {
            png
        };
        packed.extend_from_slice(bytes);
        index.push_str(&format!("{fields}\t{}\n", bytes.len()));
    }
    assert!(rest.is_empty(), "Unindexed Lucide icons");
    fs::write(out.join("lucide.bin"), packed)?;
    for (name, text) in [
        ("lucide", index),
        ("emoji", fs::read_to_string(catalog.join("emoji.tsv"))?),
    ] {
        let file = fs::File::create(out.join(format!("{name}.tsv.z")))?;
        let mut encoder = ZlibEncoder::new(file, Compression::best());
        encoder.write_all(text.as_bytes())?;
        encoder.finish()?;
    }
    Ok(())
}

// The Lucide renderer produces white strokes and transparent backgrounds.
// Store the identical RGB channels just once. Preserve future color icons.
fn compact_png(src: &[u8]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut reader = png::Decoder::new(Cursor::new(src)).read_info()?;
    let mut pixels = vec![0; reader.output_buffer_size().expect("Lucide icon too large")];
    let frame = reader.next_frame(&mut pixels)?;
    if frame.color_type != png::ColorType::Rgba || frame.bit_depth != png::BitDepth::Eight {
        return Ok(src.to_vec());
    }
    let mut gray_alpha = Vec::with_capacity(pixels.len() / 2);
    for pixel in pixels.chunks_exact(4) {
        if pixel[0] != pixel[1] || pixel[1] != pixel[2] {
            return Ok(src.to_vec());
        }
        gray_alpha.extend_from_slice(&pixel[2..]);
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, frame.width, frame.height);
    encoder.set_color(png::ColorType::GrayscaleAlpha);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    encoder.set_filter(png::Filter::NoFilter);
    encoder.write_header()?.write_image_data(&gray_alpha)?;
    Ok(bytes)
}
