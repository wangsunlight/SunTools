use anyhow::{Context, Result};
use image::{ImageBuffer, Rgba};
use std::borrow::Cow;

fn scaled_dimensions(width: u32, height: u32, max_dim: u32) -> (u32, u32) {
    let max_dim = max_dim.max(1);
    if width <= max_dim && height <= max_dim {
        return (width, height);
    }
    if width >= height {
        let new_w = max_dim;
        let new_h = ((height as u64 * max_dim as u64 + (width as u64 / 2)) / width as u64)
            .clamp(1, max_dim as u64) as u32;
        (new_w, new_h)
    } else {
        let new_h = max_dim;
        let new_w = ((width as u64 * max_dim as u64 + (height as u64 / 2)) / height as u64)
            .clamp(1, max_dim as u64) as u32;
        (new_w, new_h)
    }
}

fn prepare_ocr_image(
    rgba: &[u8],
    width: u32,
    height: u32,
    max_dim: u32,
) -> Result<(Cow<'_, [u8]>, u32, u32)> {
    let len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("图片尺寸溢出"))?;
    if rgba.len() < len {
        anyhow::bail!("图片像素缓冲区长度不足");
    }
    let (target_w, target_h) = scaled_dimensions(width, height, max_dim);
    if target_w == width && target_h == height {
        return Ok((Cow::Borrowed(&rgba[..len]), width, height));
    }
    let view = ImageBuffer::<Rgba<u8>, _>::from_raw(width, height, &rgba[..len])
        .ok_or_else(|| anyhow::anyhow!("图片像素缓冲区尺寸不匹配"))?;
    let resized = image::imageops::resize(
        &view,
        target_w,
        target_h,
        image::imageops::FilterType::Triangle,
    );
    Ok((Cow::Owned(resized.into_raw()), target_w, target_h))
}

pub fn recognize_text(rgba: &[u8], width: u32, height: u32) -> Result<String> {
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

    struct WinRtGuard {
        should_uninit: bool,
    }
    impl Drop for WinRtGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { RoUninitialize() };
            }
        }
    }

    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
        anyhow::bail!("图片尺寸无效");
    }
    let len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("图片尺寸溢出"))?;
    if rgba.len() < len {
        anyhow::bail!("图片像素缓冲区长度不足");
    }

    let _winrt = match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
        Ok(()) => WinRtGuard {
            should_uninit: true,
        },
        Err(err) if err.code().0 == windows_sys::Win32::Foundation::RPC_E_CHANGED_MODE => {
            WinRtGuard {
                should_uninit: false,
            }
        }
        Err(err) => anyhow::bail!("初始化 Windows OCR 运行时失败: {err}"),
    };

    let engine = OcrEngine::TryCreateFromUserProfileLanguages()
        .context("未能初始化 Windows 离线 OCR 引擎（请在系统设置中安装对应语言包）")?;
    let max_dim = OcrEngine::MaxImageDimension().unwrap_or(2600).max(1);
    let (pixels, eff_w, eff_h) = prepare_ocr_image(&rgba[..len], width, height, max_dim)?;

    let buf =
        CryptographicBuffer::CreateFromByteArray(&pixels).context("创建 OCR 图像缓冲区失败")?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buf,
        BitmapPixelFormat::Rgba8,
        eff_w as i32,
        eff_h as i32,
    )
    .context("创建 SoftwareBitmap 失败")?;
    let result = engine
        .RecognizeAsync(&bitmap)
        .context("启动 OCR 识别失败")?
        .join()
        .context("执行 OCR 识别失败")?;

    let lines = result.Lines().context("读取 OCR 行结果失败")?;
    let mut out = Vec::with_capacity(lines.Size().unwrap_or(0) as usize);
    for line in lines {
        if let Ok(t) = line.Text() {
            let s = t.to_string_lossy();
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
    Ok(out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepare_ocr_image_keeps_within_limit_and_downscales_oversized() {
        let small = vec![255u8; 40 * 20 * 4];
        let (buf, w, h) = prepare_ocr_image(&small, 40, 20, 100).unwrap();
        assert!(matches!(buf, Cow::Borrowed(_)));
        assert_eq!((w, h), (40, 20));

        let wide = vec![128u8; 400 * 100 * 4];
        let (buf, w, h) = prepare_ocr_image(&wide, 400, 100, 100).unwrap();
        assert!(matches!(buf, Cow::Owned(_)));
        assert_eq!((w, h), (100, 25));
        assert_eq!(buf.len(), (w * h * 4) as usize);

        assert_eq!(scaled_dimensions(3840, 2160, 2600), (2600, 1463));
        assert_eq!(scaled_dimensions(100, 5000, 2600), (52, 2600));
        assert_eq!(scaled_dimensions(1, 5000, 100), (1, 100));
    }
}
