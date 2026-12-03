//! The only native media-write capability is a document chosen by the person in Android's picker.
use serde::{Deserialize, Serialize};
use tauri::{Webview, plugin::TauriPlugin};

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(super) enum SaveRequest {
    Begin {
        name: String,
        mime: String,
        size: u64,
    },
    Append {
        id: String,
        offset: u64,
        data: String,
    },
    Finish {
        id: String,
    },
    Abort {
        id: String,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub(super) enum SaveReply {
    Started { id: String },
    Finished { saved: bool },
    Ack(()),
}

#[cfg(target_os = "android")]
struct MediaSave(tauri::plugin::PluginHandle<tauri::Wry>);

pub(super) fn init() -> TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::new("media-save")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                use tauri::Manager;
                let handle =
                    _api.register_android_plugin("dev.crossagents.android", "MediaSavePlugin")?;
                _app.manage(MediaSave(handle));
            }
            Ok(())
        })
        .build()
}

#[tauri::command]
pub(super) async fn media_save(
    webview: Webview,
    request: SaveRequest,
) -> Result<SaveReply, String> {
    super::ensure_main_webview(&webview)?;
    #[cfg(target_os = "android")]
    {
        use tauri::Manager;
        let handle = webview.state::<MediaSave>();
        let command = match &request {
            SaveRequest::Begin { .. } => "begin",
            SaveRequest::Append { .. } => "append",
            SaveRequest::Finish { .. } => "finish",
            SaveRequest::Abort { .. } => "abort",
        };
        handle
            .inner()
            .0
            .run_mobile_plugin_async(command, request)
            .await
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = request;
        Err("文件保存仅在 Android 上可用".into())
    }
}

#[cfg(test)]
mod tests {
    use super::{SaveReply, SaveRequest};
    use serde_json::json;

    #[test]
    fn request_fields_match_the_android_plugin_contract() {
        for payload in [
            json!({"action":"begin","name":"报告.pdf","mime":"application/pdf","size":15_668_733}),
            json!({"action":"append","id":"save","offset":262_144,"data":"AA=="}),
            json!({"action":"finish","id":"save"}),
            json!({"action":"abort","id":"save"}),
        ] {
            let request: SaveRequest = serde_json::from_value(payload.clone()).unwrap();
            assert_eq!(serde_json::to_value(request).unwrap(), payload);
        }
    }

    #[test]
    fn native_replies_preserve_save_confirmation_and_cancellation() {
        for payload in [
            json!({"id":"save"}),
            json!(null),
            json!({"saved":true}),
            json!({"saved":false}),
        ] {
            let reply: SaveReply = serde_json::from_value(payload.clone()).unwrap();
            assert_eq!(serde_json::to_value(reply).unwrap(), payload);
        }
        assert!(serde_json::from_value::<SaveReply>(json!({})).is_err());
    }
}
