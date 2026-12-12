//! Windows 剪贴板截图读取。
//!
//! gpui 0.2.2 的 `ClipboardItem` 只认注册表里的 PNG/GIF/JPEG/SVG 格式，
//! 而系统截图、Snipaste、微信截图等常常只放 `CF_DIB` 位图，导致 Ctrl+V
//! 在游戏里读不到。这里直接读原生剪贴板，并把 DIB 转成 PNG data URL。

#[cfg(windows)]
pub fn screenshot_data_url() -> Option<String> {
    use windows::Win32::System::DataExchange::{CloseClipboard, OpenClipboard};

    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let result = read_best_image();
        let _ = CloseClipboard();
        result
    }
}

#[cfg(not(windows))]
pub fn screenshot_data_url() -> Option<String> {
    None
}

#[cfg(windows)]
fn read_best_image() -> Option<String> {
    use windows::core::w;
    use windows::Win32::System::DataExchange::{
        IsClipboardFormatAvailable, RegisterClipboardFormatW,
    };
    use windows::Win32::System::Ole::CF_DIB;

    // 有些截图工具会同时放 PNG，优先直接取，避免一次 DIB 转换。
    for (name, mime) in [
        (w!("PNG"), "image/png"),
        (w!("JFIF"), "image/jpeg"),
        (w!("GIF"), "image/gif"),
    ] {
        let format = unsafe { RegisterClipboardFormatW(name) };
        if format == 0 || unsafe { IsClipboardFormatAvailable(format) }.is_err() {
            continue;
        }
        if let Some(bytes) = read_clipboard_bytes(format) {
            if !bytes.is_empty() {
                return Some(format!(
                    "data:{mime};base64,{}",
                    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes)
                ));
            }
        }
    }

    // 截图工具可能放 CF_DIB，也可能放 CF_DIBSECTION；两者内存布局相同。
    let dib_formats = [
        CF_DIB.0 as u32,
        unsafe { RegisterClipboardFormatW(w!("CF_DIBSECTION")) },
    ];
    for format in dib_formats {
        if format == 0 || unsafe { IsClipboardFormatAvailable(format) }.is_err() {
            continue;
        }
        if let Some(bytes) = read_clipboard_bytes(format) {
            if let Some(png) = dib_to_png(&bytes) {
                return Some(format!(
                    "data:image/png;base64,{}",
                    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &png)
                ));
            }
        }
    }
    None
}

#[cfg(windows)]
fn read_clipboard_bytes(format: u32) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::GetClipboardData;
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    unsafe {
        let handle = GetClipboardData(format).ok()?;
        let global = HGLOBAL(handle.0);
        let ptr = GlobalLock(global);
        if ptr.is_null() {
            return None;
        }
        let size = GlobalSize(global);
        let bytes = std::slice::from_raw_parts(ptr as *const u8, size).to_vec();
        let _ = GlobalUnlock(global);
        Some(bytes)
    }
}

/// 把 24/32 bpp 的 CF_DIB / CF_DIBSECTION 转成 PNG，兼容 BI_RGB 与 BI_BITFIELDS。
#[cfg(windows)]
fn dib_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Cursor;

    let header = bytes.get(0..40)?;
    let header_size = u32::from_le_bytes(header[0..4].try_into().ok()?) as usize;
    if header_size < 40 {
        return None;
    }
    let width = i32::from_le_bytes(header[4..8].try_into().ok()?);
    let height_signed = i32::from_le_bytes(header[8..12].try_into().ok()?);
    let bpp = u16::from_le_bytes(header[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(header[16..20].try_into().ok()?);
    if width <= 0 || height_signed == 0 || compression > 3 || (bpp != 24 && bpp != 32) {
        return None;
    }

    let channel = |pixel: u32, mask: u32| -> u8 {
        if mask == 0 {
            return 0;
        }
        let shift = mask.trailing_zeros();
        let span = mask >> shift;
        let value = (pixel & mask) >> shift;
        ((value as f64 * 255.0 / span as f64).round() as u8).min(255)
    };
    let (red_mask, green_mask, blue_mask, alpha_mask, pixel_offset) = if compression == 3 {
        if header_size == 40 {
            let masks = bytes.get(40..52)?;
            (
                u32::from_le_bytes(masks[0..4].try_into().ok()?),
                u32::from_le_bytes(masks[4..8].try_into().ok()?),
                u32::from_le_bytes(masks[8..12].try_into().ok()?),
                0u32,
                52usize,
            )
        } else {
            let masks = bytes.get(40..56)?;
            (
                u32::from_le_bytes(masks[0..4].try_into().ok()?),
                u32::from_le_bytes(masks[4..8].try_into().ok()?),
                u32::from_le_bytes(masks[8..12].try_into().ok()?),
                u32::from_le_bytes(masks[12..16].try_into().ok()?),
                header_size,
            )
        }
    } else {
        (
            0x00FF_0000u32,
            0x0000_FF00u32,
            0x0000_00FFu32,
            0u32,
            header_size,
        )
    };

    let top_down = height_signed < 0;
    let width = width as u32;
    let height = height_signed.unsigned_abs();
    let stride = ((width as usize * bpp as usize + 31) / 32) * 4;
    let needed = pixel_offset
        .checked_add(stride.checked_mul(height as usize)?)?;
    let pixels = bytes.get(pixel_offset..needed)?;

    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    for y in 0..height as usize {
        let source_row = if top_down { y } else { height as usize - 1 - y };
        let row = &pixels[source_row * stride..(source_row + 1) * stride];
        for x in 0..width as usize {
            let source = if bpp == 32 { x * 4 } else { x * 3 };
            let red;
            let green;
            let blue;
            let alpha;
            if compression == 3 {
                let pixel = if bpp == 32 {
                    u32::from_le_bytes(row[source..source + 4].try_into().ok()?)
                } else {
                    row[source] as u32 | ((row[source + 1] as u32) << 8) | ((row[source + 2] as u32) << 16)
                };
                red = channel(pixel, red_mask);
                green = channel(pixel, green_mask);
                blue = channel(pixel, blue_mask);
                alpha = if alpha_mask == 0 { 255 } else { channel(pixel, alpha_mask) };
            } else {
                blue = row[source];
                green = row[source + 1];
                red = row[source + 2];
                alpha = if bpp == 32 { row[source + 3] } else { 255 };
            }
            let target = (y * width as usize + x) * 4;
            rgba[target] = red;
            rgba[target + 1] = green;
            rgba[target + 2] = blue;
            rgba[target + 3] = alpha;
        }
    }

    let image = image::RgbaImage::from_raw(width, height, rgba)?;
    let mut output = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut output), image::ImageFormat::Png)
        .ok()?;
    Some(output)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn sample_dib() -> Vec<u8> {
        let mut bytes = vec![0u8; 40 + 8];
        bytes[0..4].copy_from_slice(&40u32.to_le_bytes());
        bytes[4..8].copy_from_slice(&1u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&2u32.to_le_bytes());
        bytes[12..14].copy_from_slice(&1u16.to_le_bytes());
        bytes[14..16].copy_from_slice(&32u16.to_le_bytes());
        // 底行先存：绿色；顶行后存：红色。
        bytes[40..44].copy_from_slice(&[0, 255, 0, 255]);
        bytes[44..48].copy_from_slice(&[0, 0, 255, 255]);
        bytes
    }

    #[test]
    fn dib_to_png_flips_bottom_up_rows_and_keeps_alpha() {
        let png = dib_to_png(&sample_dib()).unwrap();
        let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(decoded.get_pixel(0, 1).0, [0, 255, 0, 255]);
    }

    #[test]
    fn dib_to_png_accepts_bitfields_screenshots() {
        let mut bytes = vec![0u8; 40 + 12 + 4];
        bytes[0..4].copy_from_slice(&40u32.to_le_bytes());
        bytes[4..8].copy_from_slice(&1u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&1u32.to_le_bytes());
        bytes[12..14].copy_from_slice(&1u16.to_le_bytes());
        bytes[14..16].copy_from_slice(&32u16.to_le_bytes());
        bytes[16..20].copy_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
        bytes[40..44].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
        bytes[44..48].copy_from_slice(&0x0000_FF00u32.to_le_bytes());
        bytes[48..52].copy_from_slice(&0x0000_00FFu32.to_le_bytes());
        bytes[52..56].copy_from_slice(&0x00FF_0000u32.to_le_bytes());

        let png = dib_to_png(&bytes).unwrap();
        let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
    }
}
