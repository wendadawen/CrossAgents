#[cfg(windows)]
use std::sync::Mutex;
#[cfg(any(windows, target_os = "macos"))]
use std::time::Duration;
#[cfg(any(windows, target_os = "macos"))]
use tauri::Webview;

#[cfg(target_os = "macos")]
pub(super) async fn capture_macos(tab: Webview) -> Result<Vec<u8>, String> {
    use block2::RcBlock;
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
    use objc2_foundation::{NSDictionary, NSError};
    use objc2_web_kit::WKWebView;
    use std::cell::RefCell;

    let (send, receive) = tokio::sync::oneshot::channel();
    tab.with_webview(move |view| {
        let send = RefCell::new(Some(send));
        let callback = RcBlock::new(move |image: *mut NSImage, _error: *mut NSError| {
            // WebKit calls back on the main thread. The image is borrowed for this callback.
            let png = unsafe { image.as_ref() }
                .and_then(|image| image.TIFFRepresentation())
                .and_then(|tiff| NSBitmapImageRep::imageRepWithData(&tiff))
                .and_then(|bitmap| unsafe {
                    bitmap.representationUsingType_properties(
                        NSBitmapImageFileType::PNG,
                        &NSDictionary::new(),
                    )
                })
                .map(|data| data.to_vec())
                .filter(|bytes| bytes.len() <= 32 * 1024 * 1024)
                .ok_or_else(|| "系统未能生成浏览器截图".to_owned());
            if let Some(send) = send.borrow_mut().take() {
                let _ = send.send(png);
            }
        });
        // Tauri exposes this WKWebView pointer only on the UI thread.
        let webview = unsafe { &*view.inner().cast::<WKWebView>() };
        unsafe { webview.takeSnapshotWithConfiguration_completionHandler(None, &callback) };
    })
    .map_err(|err| err.to_string())?;
    tokio::time::timeout(Duration::from_secs(8), receive)
        .await
        .map_err(|_| "浏览器截图超时".to_owned())?
        .map_err(|err| err.to_string())?
}

#[cfg(windows)]
pub(super) async fn capture_windows(tab: Webview) -> Result<Vec<u8>, String> {
    use std::sync::Arc;
    use webview2_com::{
        CapturePreviewCompletedHandler,
        Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
    };
    use windows::Win32::System::Com::{
        IStream, STREAM_SEEK_SET, StructuredStorage::CreateStreamOnHGlobal,
    };

    fn read(stream: &IStream) -> windows::core::Result<Vec<u8>> {
        let mut output = Vec::new();
        let mut chunk = [0_u8; 16384];
        // The callback runs on the WebView2 apartment that owns the stream.
        unsafe { stream.Seek(0, STREAM_SEEK_SET, None)? };
        loop {
            let mut count = 0;
            unsafe {
                stream
                    .Read(
                        chunk.as_mut_ptr().cast(),
                        chunk.len() as u32,
                        Some(&mut count),
                    )
                    .ok()?
            };
            if count == 0 {
                break;
            }
            if output.len() + count as usize > 32 * 1024 * 1024 {
                return Err(windows::core::Error::from_hresult(
                    windows::Win32::Foundation::E_OUTOFMEMORY,
                ));
            }
            output.extend_from_slice(&chunk[..count as usize]);
        }
        Ok(output)
    }

    let (send, receive) = tokio::sync::oneshot::channel();
    let send = Arc::new(Mutex::new(Some(send)));
    tab.with_webview(move |webview| {
        let callback_send = send.clone();
        // Both COM objects are created and used on the WebView2 UI thread.
        let capture = unsafe {
            (|| -> windows::core::Result<()> {
                let browser = webview.controller().CoreWebView2()?;
                let stream = CreateStreamOnHGlobal(Default::default(), true)?;
                let callback_stream = stream.clone();
                let handler = CapturePreviewCompletedHandler::create(Box::new(move |status| {
                    let result = status
                        .and_then(|()| read(&callback_stream))
                        .map_err(|err| err.to_string());
                    if let Some(send) = callback_send.lock().expect("browser capture").take() {
                        let _ = send.send(result);
                    }
                    Ok(())
                }));
                browser.CapturePreview(
                    COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                    &stream,
                    &handler,
                )
            })()
        };
        if let Err(error) = capture
            && let Some(send) = send.lock().expect("browser capture").take()
        {
            let _ = send.send(Err(error.to_string()));
        }
    })
    .map_err(|err| err.to_string())?;
    tokio::time::timeout(Duration::from_secs(8), receive)
        .await
        .map_err(|_| "浏览器截图超时".to_owned())?
        .map_err(|err| err.to_string())?
}
