use std::{ffi::c_void, num::NonZeroU32, time::Duration};

fn open_clipboard_backoff(window: Option<*mut c_void>) -> Result<clipboard_win::Clipboard, String> {
    let delays = [5u64, 10, 15, 25, 40, 50, 50, 50, 50];
    for (idx, ms) in delays.iter().copied().enumerate() {
        let attempt = match window {
            Some(hwnd) => clipboard_win::Clipboard::new_attempts_for(hwnd, 2),
            None => clipboard_win::Clipboard::new_attempts(2),
        };
        if let Ok(guard) = attempt {
            return Ok(guard);
        }
        if idx + 1 < delays.len() {
            std::thread::sleep(Duration::from_millis(ms));
        }
    }
    Err("暂时无法访问系统剪贴板。".into())
}

pub fn write_image(window: *mut c_void, bytes: &[u8]) -> Result<(), String> {
    use clipboard_win::{formats::CF_DIBV5, raw};

    let invalid = "无法读取收据图片。";
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(invalid.into());
    }
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|_| invalid)?;
    let (width, height) = reader.info().size();
    if !(1..=2048).contains(&width) || !(1..=2048).contains(&height) {
        return Err(invalid.into());
    }
    let mut raw_pixels = vec![0; reader.output_buffer_size().ok_or(invalid)?];
    let info = reader.next_frame(&mut raw_pixels).map_err(|_| invalid)?;
    let src = &raw_pixels[..info.buffer_size()];
    let mut rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => src.to_vec(),
        png::ColorType::Rgb => src
            .chunks_exact(3)
            .flat_map(|px| [px[0], px[1], px[2], 0xff])
            .collect(),
        png::ColorType::GrayscaleAlpha => src
            .chunks_exact(2)
            .flat_map(|px| [px[0], px[0], px[0], px[1]])
            .collect(),
        png::ColorType::Grayscale => src.iter().flat_map(|&g| [g, g, g, 0xff]).collect(),
        _ => return Err(invalid.into()),
    };
    let pixel_bytes = rgba.len();
    // A top-down 32-bit BITMAPV5HEADER with BGRA pixels and an sRGB color space.
    let mut dib = vec![0; 124];
    let mut field =
        |offset, value: u32| dib[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    field(0, 124);
    field(4, width);
    field(8, (-(height as i32)) as u32);
    field(12, (32 << 16) | 1); // Bit count and planes.
    field(16, 3); // BI_BITFIELDS.
    field(20, pixel_bytes as u32);
    field(40, 0x00ff_0000);
    field(44, 0x0000_ff00);
    field(48, 0x0000_00ff);
    field(52, 0xff00_0000);
    field(56, 0x7352_4742); // LCS_sRGB.
    field(108, 4); // LCS_GM_IMAGES.
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    dib.extend_from_slice(&rgba);

    let png = raw::register_format("PNG").ok_or("无法注册剪贴板图片格式。")?;
    let _clipboard = open_clipboard_backoff(Some(window))?;
    raw::empty().map_err(|_| "无法准备系统剪贴板。")?;
    raw::set_without_clear(png.get(), bytes).map_err(|_| "无法复制收据图片。")?;
    raw::set_without_clear(CF_DIBV5, &dib).map_err(|_| "无法复制收据图片。")?;
    Ok(())
}

pub fn write(window: *mut c_void, value: &str) -> Result<NonZeroU32, String> {
    use clipboard_win::{options::NoClear, raw};

    let marker = raw::register_format("ExcludeClipboardContentFromMonitorProcessing")
        .ok_or("Windows 剪贴板保护不可用。")?;
    let _clipboard = open_clipboard_backoff(Some(window))?;
    raw::empty().map_err(|_| "无法准备系统剪贴板。")?;
    raw::set_without_clear(marker.get(), &[1]).map_err(|_| "无法保护本次剪贴板内容。")?;
    raw::set_string_with(value, NoClear).map_err(|_| "无法写入系统剪贴板。")?;
    raw::seq_num().ok_or_else(|| "无法读取本次剪贴板编号。".into())
}

pub fn clear(sequence: NonZeroU32) -> bool {
    use clipboard_win::raw;

    if raw::seq_num() != Some(sequence) {
        return true;
    }
    let Ok(_clipboard) = open_clipboard_backoff(None) else {
        return false;
    };
    raw::seq_num() != Some(sequence) || raw::empty().is_ok()
}
