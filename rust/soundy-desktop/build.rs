use std::env;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let icon_png = PathBuf::from("../../build/icon.png");
    println!("cargo:rerun-if-changed={}", icon_png.display());
    println!("cargo:rerun-if-changed=build.rs");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if !icon_png.is_file() {
        return;
    }

    let Ok(out_dir) = env::var("OUT_DIR").map(PathBuf::from) else {
        return;
    };
    let ico_path = out_dir.join("soundy.ico");
    if let Err(err) = build_ico(&icon_png, &ico_path) {
        println!("cargo:warning=Could not generate soundy.ico: {err}");
        return;
    }

    let rc_path = out_dir.join("soundy.rc");
    if fs::write(&rc_path, "1 ICON \"soundy.ico\"\n").is_err() {
        return;
    }

    let obj_path = out_dir.join("soundy_res.o");
    let windres_candidates = ["windres", "x86_64-w64-mingw32-windres"];
    for tool in windres_candidates {
        let status = Command::new(tool)
            .arg(&rc_path)
            .arg("-O")
            .arg("coff")
            .arg("-o")
            .arg(&obj_path)
            .current_dir(&out_dir)
            .status();
        if matches!(status, Ok(st) if st.success()) {
            println!("cargo:rustc-link-arg-bin=soundy-desktop={}", obj_path.display());
            return;
        }
    }
}

fn decode_png_rgba(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut decoder = png::Decoder::new(BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("png buffer size")?];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let bytes = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for chunk in bytes.chunks_exact(3) {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            out
        }
        _ => return Err("unsupported PNG color type".into()),
    };
    Ok((info.width, info.height, rgba))
}

fn resize_rgba(src: &[u8], sw: u32, sh: u32, tw: u32, th: u32) -> Vec<u8> {
    let mut out = vec![0u8; (tw * th * 4) as usize];
    for y in 0..th {
        for x in 0..tw {
            // 2x2 supersampled bilinear filter for clean icon downscaling.
            let fx = (x as f32 + 0.5) * (sw as f32 / tw as f32) - 0.5;
            let fy = (y as f32 + 0.5) * (sh as f32 / th as f32) - 0.5;
            let x0 = (fx.floor().max(0.0) as u32).min(sw - 1);
            let y0 = (fy.floor().max(0.0) as u32).min(sh - 1);
            let x1 = (x0 + 1).min(sw - 1);
            let y1 = (y0 + 1).min(sh - 1);
            let dx = (fx - fx.floor()).clamp(0.0, 1.0);
            let dy = (fy - fy.floor()).clamp(0.0, 1.0);
            let idx = |px: u32, py: u32| -> usize { ((py * sw + px) * 4) as usize };
            let i00 = idx(x0, y0);
            let i10 = idx(x1, y0);
            let i01 = idx(x0, y1);
            let i11 = idx(x1, y1);
            let di = ((y * tw + x) * 4) as usize;
            for c in 0..4 {
                let v00 = src[i00 + c] as f32;
                let v10 = src[i10 + c] as f32;
                let v01 = src[i01 + c] as f32;
                let v11 = src[i11 + c] as f32;
                let top = v00 * (1.0 - dx) + v10 * dx;
                let bot = v01 * (1.0 - dx) + v11 * dx;
                out[di + c] = (top * (1.0 - dy) + bot * dy).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

fn encode_png_rgba(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(rgba).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

fn encode_bmp_ico_entry(size: u32, rgba: &[u8]) -> Vec<u8> {
    let xor_len = (size * size * 4) as usize;
    let and_stride = ((size + 31) / 32 * 4) as usize;
    let and_len = and_stride * size as usize;
    let mut out = Vec::with_capacity(40 + xor_len + and_len);

    // BITMAPINFOHEADER (40 bytes)
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(size as i32).to_le_bytes());
    out.extend_from_slice(&((size * 2) as i32).to_le_bytes()); // XOR + AND height
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bpp
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&((xor_len + and_len) as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);

    // Bottom-up BGRA pixels.
    for row in (0..size).rev() {
        for col in 0..size {
            let si = ((row * size + col) * 4) as usize;
            out.push(rgba[si + 2]);
            out.push(rgba[si + 1]);
            out.push(rgba[si]);
            out.push(rgba[si + 3]);
        }
    }
    // 1bpp AND mask (0 = use per-pixel alpha in 32bpp DIB).
    out.resize(out.len() + and_len, 0u8);
    out
}

fn build_ico(png_path: &Path, ico_path: &Path) -> Result<(), String> {
    let (w, h, rgba) = decode_png_rgba(png_path)?;
    let sizes = [16u32, 32, 48, 64];
    let mut payloads: Vec<(u8, Vec<u8>)> = Vec::with_capacity(sizes.len() + 1);
    for sz in sizes {
        let resized = resize_rgba(&rgba, w, h, sz, sz);
        payloads.push((sz as u8, encode_bmp_ico_entry(sz, &resized)));
    }
    let big = if w == 256 && h == 256 {
        rgba
    } else {
        resize_rgba(&rgba, w, h, 256, 256)
    };
    payloads.push((0u8, encode_png_rgba(256, 256, &big)?)); // 0 means 256 in ICO directory

    let file = File::create(ico_path).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::new(file);
    writer.write_all(&0u16.to_le_bytes()).map_err(|e| e.to_string())?;
    writer.write_all(&1u16.to_le_bytes()).map_err(|e| e.to_string())?;
    writer
        .write_all(&(payloads.len() as u16).to_le_bytes())
        .map_err(|e| e.to_string())?;

    let mut offset = 6u32 + (payloads.len() as u32) * 16;
    for (dim, data) in &payloads {
        writer.write_all(&[*dim, *dim, 0, 0]).map_err(|e| e.to_string())?;
        writer.write_all(&1u16.to_le_bytes()).map_err(|e| e.to_string())?;
        writer.write_all(&32u16.to_le_bytes()).map_err(|e| e.to_string())?;
        writer
            .write_all(&(data.len() as u32).to_le_bytes())
            .map_err(|e| e.to_string())?;
        writer.write_all(&offset.to_le_bytes()).map_err(|e| e.to_string())?;
        offset += data.len() as u32;
    }
    for (_, data) in payloads {
        writer.write_all(&data).map_err(|e| e.to_string())?;
    }
    writer.flush().map_err(|e| e.to_string())?;
    Ok(())
}
