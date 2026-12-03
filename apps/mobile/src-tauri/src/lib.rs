mod dial;
mod media_save;
mod pool;

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crossagents_link_wasm::http1::{
    SseError, build_http1_request, read_http1_response, stream_http1_sse,
};
use crossagents_link_wasm::protocol::{
    Hello, PairedRecord, decode_invite, parse_target, parsed_invite_target, read_reply_line,
    sanitized_relay_string, write_hello_line,
};
use serde::{Deserialize, Serialize};
use tauri::{State, Webview, WebviewUrl, WebviewWindowBuilder, ipc::Channel, webview::NewWindowResponse};
use tokio::io::BufReader;

use crate::dial::{NativeSession, REQUEST_TIMEOUT, dial_hub, is_direct, json_err, parse_addrs};
use crate::pool::LinkPool;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeConnectConfig {
    endpoint: String,
    #[serde(default)]
    slot_key: Option<String>,
    #[serde(default)]
    relay: Option<String>,
    #[serde(default)]
    custom_relay: bool,
    #[serde(default)]
    addrs: Vec<String>,
    token: String,
    #[serde(default)]
    os: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConnectReply {
    session_id: u64,
    relay: String,
    direct: bool,
}

#[derive(Serialize)]
struct HttpReply {
    status: u16,
    body: String,
}

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum NativeLinkEvent {
    Path { direct: bool },
    Closed,
}

#[derive(Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum NativeSseFrame {
    Event {
        data: String,
    },
    Error {
        code: String,
        status: u16,
        message: String,
    },
}

fn ensure_main_webview(webview: &Webview) -> Result<(), String> {
    if webview.label() == "main" {
        Ok(())
    } else {
        Err("This browser page cannot access CrossAgents".into())
    }
}

fn is_allowed_navigation(url: &tauri::Url) -> bool {
    #[cfg(debug_assertions)]
    if url.scheme() == "http"
        && url.host_str() == Some("localhost")
        && url.port() == Some(1420)
        && url.username().is_empty()
        && url.password().is_none()
    {
        return true;
    }
    url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            (url.scheme(), url.host_str()),
            ("http" | "https", Some("tauri.localhost")) | ("tauri", Some("localhost"))
        )
}

#[derive(Serialize)]
#[serde(untagged)]
enum InvitePreviewReply {
    Ok {
        ok: bool,
        host: String,
        expires: i64,
        has_relay: bool,
        relay: Option<String>,
        custom_relay: bool,
        lan_addrs: usize,
    },
    Err {
        ok: bool,
        error: String,
    },
}

#[derive(Serialize)]
#[serde(untagged)]
enum RedeemInviteReply {
    Ok {
        ok: bool,
        paired: Box<PairedRecord>,
    },
    Err {
        ok: bool,
        error: String,
        code: &'static str,
    },
}

#[tauri::command]
fn link_decode_invite(webview: Webview, code: String) -> InvitePreviewReply {
    if ensure_main_webview(&webview).is_err() {
        return InvitePreviewReply::Err {
            ok: false,
            error: "This browser page cannot access CrossAgents".into(),
        };
    }
    match decode_invite(&code) {
        Ok(inv) => {
            let has_relay = inv.relay.is_some();
            let relay = sanitized_relay_string(&inv);
            let lan_addrs = inv.addrs.len();
            InvitePreviewReply::Ok {
                ok: true,
                host: inv.host,
                expires: inv.expires,
                has_relay,
                relay,
                custom_relay: inv.custom_relay,
                lan_addrs,
            }
        }
        Err(error) => InvitePreviewReply::Err { ok: false, error },
    }
}

#[tauri::command]
async fn link_redeem_invite(
    webview: Webview,
    code: String,
    device_name: String,
    os: String,
) -> Result<RedeemInviteReply, String> {
    ensure_main_webview(&webview)?;
    let invite = match decode_invite(&code) {
        Ok(inv) => inv,
        Err(error) => {
            return Ok(RedeemInviteReply::Err {
                ok: false,
                error,
                code: "bad_config",
            });
        }
    };
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    if invite.expires <= now_secs {
        return Ok(RedeemInviteReply::Err {
            ok: false,
            error: "这个配对码已经过期，请在 Hub 上重新生成一个".into(),
            code: "bad_config",
        });
    }
    let (endpoint_id, preferred_relay, custom_relay) = match parsed_invite_target(&invite) {
        Ok(target) => target,
        Err(error) => {
            return Ok(RedeemInviteReply::Err {
                ok: false,
                error,
                code: "bad_config",
            });
        }
    };
    let name = device_name.trim();
    let name = if name.is_empty() { "我的 Android" } else { name };
    let os = os.trim();
    let os = if os.is_empty() { "android" } else { os };
    let addrs = parse_addrs(&invite.addrs);

    let (endpoint, conn, active_relay) =
        match dial_hub(endpoint_id, preferred_relay, custom_relay, addrs, None).await {
            Ok(ok) => ok,
            Err(err) => {
                return Ok(RedeemInviteReply::Err {
                    ok: false,
                    error: err.message,
                    code: err.code,
                });
            }
        };

    let outcome = match tokio::time::timeout(REQUEST_TIMEOUT, async {
        let (mut send, recv) = conn
            .open_bi()
            .await
            .map_err(|e| format!("无法打开加密流：{e}"))?;
        write_hello_line(
            &mut send,
            &Hello::Redeem {
                secret: invite.secret.clone(),
                name: name.to_owned(),
                os: Some(os.to_owned()),
            },
        )
        .await?;
        let mut recv = BufReader::new(recv);
        let reply = read_reply_line(&mut recv).await?;
        conn.close(0u32.into(), b"redeem-done");
        if !reply.ok {
            return Err(reply.error.unwrap_or_else(|| "Hub 拒绝了该配对码".into()));
        }
        let credentials = reply
            .paired
            .ok_or_else(|| "Hub 配对回复中缺少客户端凭据".to_owned())?;
        Ok::<PairedRecord, String>(PairedRecord::new(
            credentials,
            &invite,
            active_relay.to_string(),
        ))
    })
    .await
    {
        Ok(res) => res,
        Err(_) => {
            conn.close(0u32.into(), b"redeem-timeout");
            Err(format!("配对握手超时（{}s）", REQUEST_TIMEOUT.as_secs()))
        }
    };

    tokio::spawn(async move {
        let _ = tokio::time::timeout(Duration::from_secs(3), endpoint.close()).await;
    });

    match outcome {
        Ok(paired) => Ok(RedeemInviteReply::Ok {
            ok: true,
            paired: Box::new(paired),
        }),
        Err(error) => Ok(RedeemInviteReply::Err {
            ok: false,
            error,
            code: "transport",
        }),
    }
}

#[tauri::command]
async fn link_connect(
    webview: Webview,
    state: State<'_, LinkPool>,
    config: NativeConnectConfig,
    events: Channel<NativeLinkEvent>,
) -> Result<ConnectReply, String> {
    ensure_main_webview(&webview)?;
    let (endpoint_id, preferred_relay, custom_relay) =
        parse_target(&config.endpoint, config.relay.as_deref(), config.custom_relay)
            .map_err(|e| json_err("bad_config", &e))?;
    let slot_key = config
        .slot_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| config.endpoint.trim())
        .to_owned();
    let addrs = parse_addrs(&config.addrs);

    let my_id = state.next_session_id();
    let cancel_rx = state.register_dial(&slot_key, my_id);

    let (endpoint, conn, active_relay) = match dial_hub(
        endpoint_id,
        preferred_relay,
        custom_relay,
        addrs,
        Some(cancel_rx),
    )
    .await
    {
        Ok(connected) => connected,
        Err(err) => {
            state.finish_dial(&slot_key, my_id);
            return Err(json_err(err.code, &err.message));
        }
    };

    let client_os = config
        .os
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("android")
        .to_owned();
    let relay_str = active_relay.to_string();
    let direct = is_direct(&conn);
    let session = Arc::new(NativeSession::new(
        my_id,
        slot_key.clone(),
        endpoint,
        conn,
        config.token,
        client_os,
    ));

    let replaced = match state.commit_session(&slot_key, Arc::clone(&session)).await {
        Ok(prev) => prev,
        Err(discarded) => {
            tokio::spawn(async move {
                discarded.close().await;
            });
            return Err(json_err("cancelled", "连接已被新会话取代"));
        }
    };
    for prev in replaced {
        tokio::spawn(async move {
            prev.close().await;
        });
    }

    let cleanup = state.cleanup_handle();
    let watch_conn = session.watch_conn();
    let mut last_direct = direct;
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = watch_conn.closed() => break,
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
            if watch_conn.close_reason().is_some() {
                break;
            }
            let current = is_direct(&watch_conn);
            if current != last_direct {
                last_direct = current;
                if events.send(NativeLinkEvent::Path { direct: current }).is_err() {
                    break;
                }
            }
        }
        let removed = cleanup.remove_session(my_id).await;
        let _ = events.send(NativeLinkEvent::Closed);
        if let Some(removed) = removed {
            removed.close().await;
        }
    });

    Ok(ConnectReply {
        session_id: my_id,
        relay: relay_str,
        direct,
    })
}

#[tauri::command]
async fn link_request(
    webview: Webview,
    state: State<'_, LinkPool>,
    session_id: Option<u64>,
    method: String,
    path: String,
    body: Option<String>,
) -> Result<HttpReply, String> {
    ensure_main_webview(&webview)?;
    let session = state.resolve_session(session_id).await?;
    let req_bytes = build_http1_request(
        &method,
        &path,
        session.token(),
        session.client_os(),
        body.as_deref(),
        None,
    )
    .map_err(|e| json_err("bad_config", &e))?;
    let exec = async {
        let (mut send, mut recv) = session.open_pipelined_tunnel(&req_bytes).await?;
        let response = read_http1_response(&mut recv)
            .await
            .map_err(|e| json_err("transport", &e))?;
        let _ = send.finish();
        Ok::<_, String>(response)
    };
    let response = match tokio::time::timeout(REQUEST_TIMEOUT, exec).await {
        Ok(res) => res?,
        Err(_) => {
            return Err(json_err(
                "transport",
                &format!(
                    "连接请求超时（{}s，{method} {path}）",
                    REQUEST_TIMEOUT.as_secs()
                ),
            ));
        }
    };
    if response.status == 401 {
        return Err(json_err(
            "unauthorized",
            "客户端授权已失效或被 Hub 吊销，请重新扫码配对",
        ));
    }
    Ok(HttpReply {
        status: response.status,
        body: response.body,
    })
}

#[tauri::command]
async fn link_subscribe_events(
    webview: Webview,
    state: State<'_, LinkPool>,
    session_id: Option<u64>,
    since: Option<u64>,
    frames: Channel<NativeSseFrame>,
) -> Result<u64, String> {
    ensure_main_webview(&webview)?;
    let session = state.resolve_session(session_id).await?;
    let path = match since {
        Some(seq) if seq > 0 => format!("/v1/events?since={seq}"),
        _ => "/v1/events?live=true".to_owned(),
    };
    let req_bytes = build_http1_request(
        "GET",
        &path,
        session.token(),
        session.client_os(),
        None,
        Some("text/event-stream"),
    )
    .map_err(|e| json_err("bad_config", &e))?;
    let (send, recv) = match tokio::time::timeout(
        REQUEST_TIMEOUT,
        session.open_pipelined_tunnel(&req_bytes),
    )
    .await
    {
        Ok(res) => res?,
        Err(_) => {
            return Err(json_err("disconnected", "打开实时事件流超时"));
        }
    };

    let (id, cancel_rx) = state.register_sse(session.id());
    let cleanup = state.cleanup_handle();
    let watch_conn = session.watch_conn();
    tokio::spawn(async move {
        let mut keep_send = send;
        let res = tokio::select! {
            res = stream_http1_sse(recv, cancel_rx, |payload| {
                let _ = frames.send(NativeSseFrame::Event { data: payload });
            }) => res,
            _ = watch_conn.closed() => Err(SseError {
                status: 0,
                message: "QUIC 连接已关闭".into(),
            }),
        };
        cleanup.remove_sse(id);
        let _ = keep_send.finish();
        if let Err(err) = res {
            let code = if err.status == 401 {
                "unauthorized".to_owned()
            } else {
                "stream_closed".to_owned()
            };
            let _ = frames.send(NativeSseFrame::Error {
                code,
                status: err.status,
                message: err.message,
            });
        }
    });

    Ok(id)
}

#[tauri::command]
fn link_unsubscribe_events(webview: Webview, state: State<'_, LinkPool>, id: u64) {
    if ensure_main_webview(&webview).is_err() {
        return;
    }
    state.unsubscribe_sse(id);
}

#[tauri::command]
async fn link_is_closed(
    webview: Webview,
    state: State<'_, LinkPool>,
    session_id: Option<u64>,
) -> Result<bool, String> {
    ensure_main_webview(&webview)?;
    match state.resolve_session(session_id).await {
        Ok(session) => Ok(session.is_closed()),
        Err(_) => Ok(true),
    }
}

#[tauri::command]
async fn link_disconnect(
    webview: Webview,
    state: State<'_, LinkPool>,
    session_id: Option<u64>,
) -> Result<(), String> {
    ensure_main_webview(&webview)?;
    match session_id {
        Some(id) => {
            if let Some(session) = state.remove_session(id).await {
                session.close().await;
            }
        }
        None => {
            state.disconnect_all().await;
        }
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let commands: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        link_decode_invite,
        link_redeem_invite,
        link_connect,
        link_request,
        link_subscribe_events,
        link_unsubscribe_events,
        link_is_closed,
        link_disconnect,
        media_save::media_save,
    ];
    let builder = tauri::Builder::default()
        .plugin(media_save::init())
        .manage(LinkPool::<NativeSession>::default())
        .invoke_handler(move |invoke: tauri::ipc::Invoke<tauri::Wry>| {
            if invoke.message.webview_ref().label() == "main" {
                commands(invoke)
            } else {
                invoke
                    .resolver
                    .reject("This browser page cannot access CrossAgents");
                true
            }
        })
        .setup(|app| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("CrossAgents")
                .inner_size(412.0, 915.0)
                .on_navigation(is_allowed_navigation)
                .on_new_window(|_url, _| NewWindowResponse::Deny)
                .build()?;
            Ok(())
        });
    if let Err(err) = builder.run(tauri::generate_context!()) {
        eprintln!("error while running CrossAgents Android: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use crossagents_link_wasm::protocol::{Invite, PairedCredentials};

    use super::{PairedRecord, is_allowed_navigation};

    #[test]
    fn navigation_allows_only_tauri_local_origins() {
        for allowed in [
            "http://tauri.localhost/",
            "https://tauri.localhost/index.html",
            "tauri://localhost/index.html",
        ] {
            let url = tauri::Url::parse(allowed).unwrap();
            assert!(is_allowed_navigation(&url), "expected allowed: {allowed}");
        }
        for blocked in [
            "https://evil.example/",
            "http://tauri.localhost:8080/",
            "http://user@tauri.localhost/",
            "http://user:pass@tauri.localhost/",
            "javascript:alert(1)",
            "data:text/html,<h1>hi</h1>",
        ] {
            let url = tauri::Url::parse(blocked).unwrap();
            assert!(!is_allowed_navigation(&url), "expected blocked: {blocked}");
        }
    }

    #[test]
    fn invite_and_redeem_replies_preserve_snake_case_wire_fields() {
        let preview = super::InvitePreviewReply::Ok {
            ok: true,
            host: "Mac".into(),
            expires: 123,
            has_relay: true,
            relay: Some("https://relay.example/".into()),
            custom_relay: true,
            lan_addrs: 1,
        };
        let preview_json = serde_json::to_value(&preview).unwrap();
        assert_eq!(preview_json["custom_relay"], true);
        assert_eq!(preview_json["has_relay"], true);
        assert_eq!(preview_json["lan_addrs"], 1);

        let credentials: PairedCredentials = serde_json::from_value(serde_json::json!({
            "device": {
                "id": "dev-1",
                "name": "Phone",
                "level": "write",
                "created_at": "2026-01-01T00:00:00Z",
                "os": "android"
            },
            "token": "tok-1"
        }))
        .unwrap();
        let invite = Invite {
            endpoint: "ep-1".into(),
            relay: None,
            custom_relay: true,
            addrs: vec!["192.168.1.2:4433".into()],
            secret: "s1".into(),
            host: "Mac".into(),
            expires: 123,
        };
        let reply = super::RedeemInviteReply::Ok {
            ok: true,
            paired: Box::new(PairedRecord::new(
                credentials,
                &invite,
                "https://relay.example/".into(),
            )),
        };
        let reply_json = serde_json::to_value(&reply).unwrap();
        assert_eq!(reply_json["ok"], true);
        assert_eq!(reply_json["paired"]["custom_relay"], true);
        assert_eq!(reply_json["paired"]["device"]["id"], "dev-1");
        assert_eq!(reply_json["paired"]["device"]["created_at"], "2026-01-01T00:00:00Z");
        assert_eq!(reply_json["paired"]["token"], "tok-1");
        assert_eq!(reply_json["paired"]["host"], "Mac");
        assert_eq!(reply_json["paired"]["endpoint"], "ep-1");
        assert_eq!(reply_json["paired"]["relay"], "https://relay.example/");
        assert_eq!(reply_json["paired"]["addrs"][0], "192.168.1.2:4433");
    }
}
