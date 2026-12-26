//! On-demand OCR of a single displayed page. Neither paths nor PDFs cross IPC.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;

const SIDE: u32 = 1800;

#[derive(Serialize)]
pub(crate) struct Recognition {
    engine: String,
    language: String,
    words: Vec<Word>,
}

#[derive(Serialize)]
struct Word {
    text: String,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

fn decode(width: u32, height: u32, pixels: &str) -> Result<Vec<u8>, String> {
    if !(1..=SIDE).contains(&width) || !(1..=SIDE).contains(&height) {
        return Err("OCR 每边最多 1800 像素。".into());
    }
    let len = (width * height) as usize;
    if pixels.len() != len.div_ceil(3) * 4 {
        return Err("OCR 灰度图尺寸与内容不符。".into());
    }
    STANDARD
        .decode(pixels)
        .ok()
        .filter(|v| v.len() == len)
        .ok_or_else(|| "OCR 灰度图无效。".into())
}

#[cfg(windows)]
mod native {
    use super::*;
    use windows::{
        Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
        Media::Ocr::OcrEngine,
        Storage::Streams::DataWriter,
        System::Profile::AnalyticsInfo,
        Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
    };

    struct Apartment;
    impl Apartment {
        fn enter() -> windows::core::Result<Self> {
            // All WinRT objects, including the async result, are dropped on
            // this blocking thread before we balance the initialization.
            unsafe {
                RoInitialize(RO_INIT_MULTITHREADED)?;
            }
            Ok(Self)
        }
    }
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() }
        }
    }
    pub(super) fn languages() -> Result<Vec<String>, String> {
        let languages = OcrEngine::AvailableRecognizerLanguages().map_err(|e| e.to_string())?;
        Ok(languages
            .into_iter()
            .filter_map(|l| l.LanguageTag().ok().map(|s| s.to_string()))
            .collect())
    }

    pub(super) fn recognize(
        width: u32,
        height: u32,
        pixels: &[u8],
        language: &str,
    ) -> Result<Recognition, String> {
        fn run(
            width: u32,
            height: u32,
            pixels: &[u8],
            language: &str,
        ) -> windows::core::Result<Recognition> {
            let selected = OcrEngine::AvailableRecognizerLanguages()?
                .into_iter()
                .find(|l| l.LanguageTag().is_ok_and(|tag| tag.to_string() == language))
                .ok_or_else(|| {
                    windows::core::Error::from(windows::Win32::Foundation::E_INVALIDARG)
                })?;
            let engine = OcrEngine::TryCreateFromLanguage(&selected)?;
            let writer = DataWriter::new()?;
            writer.WriteBytes(pixels)?;
            let image = SoftwareBitmap::CreateCopyFromBuffer(
                &writer.DetachBuffer()?,
                BitmapPixelFormat::Gray8,
                width as i32,
                height as i32,
            )?;
            let page = engine.RecognizeAsync(&image)?.join()?;
            let mut words = vec![];
            let mut bytes = 0;
            for line in page.Lines()? {
                for item in line.Words()? {
                    let text = item.Text()?.to_string();
                    bytes += text.len();
                    if words.len() >= 20_000 || bytes > 512 * 1024 {
                        return Err(windows::core::Error::from(
                            windows::Win32::Foundation::E_BOUNDS,
                        ));
                    }
                    let b = item.BoundingRect()?;
                    words.push(Word {
                        text,
                        x: b.X,
                        y: b.Y,
                        width: b.Width,
                        height: b.Height,
                    });
                }
            }
            let version = AnalyticsInfo::VersionInfo()?.DeviceFamilyVersion()?;
            Ok(Recognition {
                engine: format!("Windows.Media.Ocr/{version}"),
                language: language.to_owned(),
                words,
            })
        }
        run(width, height, pixels, language)
            .map_err(|e| format!("本机 Windows OCR 失败，请检查语言包或页面内容。{e}"))
    }

    // WinRT caches activation factories. Closing the last apartment between
    // requests and reusing the factory can crash Windows.Media.Ocr. Keep one
    // dedicated apartment, with a bounded queue to cap memory during scans.
    pub(super) async fn submit<T: Send + 'static>(
        f: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        use std::sync::{mpsc, OnceLock};
        type Job = Box<dyn FnOnce(Result<(), String>) + Send>;
        static WORKER: OnceLock<Result<mpsc::SyncSender<Job>, String>> = OnceLock::new();
        let worker = WORKER
            .get_or_init(|| {
                let (send, recv) = mpsc::sync_channel::<Job>(1);
                std::thread::Builder::new()
                    .name("pdf-ocr".into())
                    .spawn(move || {
                        let apartment = Apartment::enter().map_err(|e| e.to_string());
                        for job in recv {
                            job(apartment.as_ref().map(|_| ()).map_err(Clone::clone));
                        }
                    })
                    .map_err(|e| e.to_string())?;
                Ok(send)
            })
            .as_ref()
            .map_err(Clone::clone)?;
        let (send, recv) = tokio::sync::oneshot::channel();
        worker
            .try_send(Box::new(move |init| {
                let _ = send.send(init.and_then(|_| f()));
            }))
            .map_err(|_| "本机 OCR 正忙，请稍后重试。")?;
        recv.await.map_err(|_| "本机 OCR 已停止。")?
    }
}

#[cfg(not(windows))]
mod native {
    use super::*;
    pub(super) async fn submit<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        f()
    }
    pub(super) fn languages() -> Result<Vec<String>, String> {
        Ok(vec![])
    }
    pub(super) fn recognize(_: u32, _: u32, _: &[u8], _: &str) -> Result<Recognition, String> {
        Err("当前系统未提供 Windows OCR。".into())
    }
}

#[tauri::command]
pub(crate) async fn pdf_ocr_languages() -> Result<Vec<String>, String> {
    native::submit(native::languages).await
}

#[tauri::command]
pub(crate) async fn pdf_recognize_page(
    width: u32,
    height: u32,
    pixels: String,
    language: String,
) -> Result<Recognition, String> {
    if language.len() > 64 || language.is_empty() {
        return Err("请选择本机已安装的 OCR 语言。".into());
    }
    native::submit(move || {
        let raw = decode(width, height, &pixels)?;
        native::recognize(width, height, &raw, &language)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grayscale_frame_must_match_dimensions() {
        assert_eq!(decode(2, 2, "AQIDBA==").unwrap(), [1, 2, 3, 4]);
        for (w, h, s) in [
            (0, 1, ""),
            (u32::MAX, 2, ""),
            (1, 1, "AQID"),
            (1, 4, "AQID"),
            (2, 2, "!!!!!!!!"),
        ] {
            assert!(decode(w, h, s).is_err());
        }
    }
    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "requires at least one installed Windows OCR language"]
    async fn windows_recognizes_local_grayscale_pages() {
        let languages = pdf_ocr_languages().await.unwrap();
        let lang = languages.first().expect("Install a Windows OCR language");
        let page = pdf_recognize_page(
            320,
            240,
            STANDARD.encode(vec![255; 320 * 240]),
            lang.clone(),
        )
        .await
        .unwrap();
        assert!(page.words.is_empty());
        assert_eq!(page.language, *lang);
        assert!(page.engine.starts_with("Windows.Media.Ocr/"));
    }
}
