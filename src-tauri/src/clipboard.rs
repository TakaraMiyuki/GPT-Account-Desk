use std::{ffi::c_void, num::NonZeroU32};

pub fn write_image(window: *mut c_void, bytes: &[u8]) -> Result<(), String> {
    use clipboard_win::{formats::CF_DIBV5, raw, Clipboard};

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
    let mut rgba = vec![0; reader.output_buffer_size().ok_or(invalid)?];
    let info = reader.next_frame(&mut rgba).map_err(|_| invalid)?;
    if info.color_type != png::ColorType::Rgba {
        return Err(invalid.into());
    }
    // A top-down 32-bit BITMAPV5HEADER with BGRA pixels and an sRGB color space.
    let mut dib = vec![0; 124];
    let mut field =
        |offset, value: u32| dib[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    field(0, 124);
    field(4, width);
    field(8, (-(height as i32)) as u32);
    field(12, (32 << 16) | 1); // Bit count and planes.
    field(16, 3); // BI_BITFIELDS.
    field(20, info.buffer_size() as u32);
    field(40, 0x00ff_0000);
    field(44, 0x0000_ff00);
    field(48, 0x0000_00ff);
    field(52, 0xff00_0000);
    field(56, 0x7352_4742); // LCS_sRGB.
    field(108, 4); // LCS_GM_IMAGES.
    for pixel in rgba[..info.buffer_size()].as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    dib.extend_from_slice(&rgba[..info.buffer_size()]);

    let png = raw::register_format("PNG").ok_or("无法注册剪贴板图片格式。")?;
    let _clipboard =
        Clipboard::new_attempts_for(window, 8).map_err(|_| "暂时无法访问系统剪贴板。")?;
    raw::empty().map_err(|_| "无法准备系统剪贴板。")?;
    raw::set_without_clear(png.get(), bytes).map_err(|_| "无法复制收据图片。")?;
    raw::set_without_clear(CF_DIBV5, &dib).map_err(|_| "无法复制收据图片。")?;
    Ok(())
}

pub fn write(window: *mut c_void, value: &str) -> Result<NonZeroU32, String> {
    use clipboard_win::{options::NoClear, raw, Clipboard};

    let marker = raw::register_format("ExcludeClipboardContentFromMonitorProcessing")
        .ok_or("Windows 剪贴板保护不可用。")?;
    let _clipboard =
        Clipboard::new_attempts_for(window, 8).map_err(|_| "暂时无法访问系统剪贴板。")?;
    raw::empty().map_err(|_| "无法准备系统剪贴板。")?;
    raw::set_without_clear(marker.get(), &[1]).map_err(|_| "无法保护本次剪贴板内容。")?;
    raw::set_string_with(value, NoClear).map_err(|_| "无法写入系统剪贴板。")?;
    raw::seq_num().ok_or_else(|| "无法读取本次剪贴板编号。".into())
}

pub fn clear(sequence: NonZeroU32) -> bool {
    use clipboard_win::{raw, Clipboard};

    if raw::seq_num() != Some(sequence) {
        return true;
    }
    let Ok(_clipboard) = Clipboard::new_attempts(8) else {
        return false;
    };
    raw::seq_num() != Some(sequence) || raw::empty().is_ok()
}
