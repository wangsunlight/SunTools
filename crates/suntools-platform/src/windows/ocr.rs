use anyhow::{Context, Result};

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

    let buf = CryptographicBuffer::CreateFromByteArray(&rgba[..len])
        .context("创建 OCR 图像缓冲区失败")?;
    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buf,
        BitmapPixelFormat::Rgba8,
        width as i32,
        height as i32,
    )
    .context("创建 SoftwareBitmap 失败")?;

    let engine = OcrEngine::TryCreateFromUserProfileLanguages()
        .context("未能初始化 Windows 离线 OCR 引擎（请在系统设置中安装对应语言包）")?;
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
