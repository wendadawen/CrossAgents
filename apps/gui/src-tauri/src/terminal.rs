use std::{collections::HashMap, sync::Mutex, time::Duration};

use eventsource_stream::Eventsource;
use futures_util::{
    StreamExt,
    future::{AbortHandle, Abortable},
};
use reqwest::{Client, StatusCode};
use tauri::{AppHandle, Manager, State, ipc::Channel};

use crate::remote::{Remote, client_headers};

#[derive(Default)]
pub struct TerminalRelays(Mutex<HashMap<String, AbortHandle>>);

#[tauri::command]
pub fn terminal_start(
    app: AppHandle,
    client: State<'_, Client>,
    relays: State<'_, TerminalRelays>,
    id: String,
    connection: String,
    frames: Channel<String>,
) -> Result<(), String> {
    if ![&id, &connection].into_iter().all(|value| {
        value.len() == 36
            && value
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    }) {
        return Err("Invalid terminal or connection ID".into());
    }
    let remote = app.state::<Remote>();
    let mut switch_rx = remote.subscribe_active_switch();
    let Some(origin_host) = remote.active_host_id() else {
        let _ = frames.send(r#"{"type":"gone"}"#.into());
        return Ok(());
    };
    let (abort, registration) = AbortHandle::new_pair();
    if let Some(previous) = relays
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(id.clone(), abort)
    {
        previous.abort();
    }
    let client = client.inner().clone();
    let app_handle = app.clone();
    tauri::async_runtime::spawn(Abortable::new(
        async move {
            let remote = app_handle.state::<Remote>();
            run_terminal_relay(
                &client,
                &remote,
                &origin_host,
                &mut switch_rx,
                &id,
                &connection,
                |frame| frames.send(frame).is_ok(),
            )
            .await;
        },
        registration,
    ));
    Ok(())
}

#[tauri::command]
pub fn terminal_stop(relays: State<'_, TerminalRelays>, id: String) {
    if let Some(abort) = relays
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(&id)
    {
        abort.abort();
    }
}

async fn run_terminal_relay<F>(
    client: &Client,
    remote: &Remote,
    origin_host: &str,
    switch_rx: &mut tokio::sync::watch::Receiver<u64>,
    id: &str,
    connection: &str,
    mut send_frame: F,
) where
    F: FnMut(String) -> bool,
{
    tokio::select! {
        biased;
        _ = switch_rx.changed() => {
            let _ = send_frame(r#"{"type":"gone"}"#.into());
        }
        _ = async {
            loop {
                if !remote.is_host_active(origin_host) {
                    let _ = send_frame(r#"{"type":"gone"}"#.into());
                    break;
                }
                match stream(client, remote, origin_host, id, connection, &mut send_frame).await {
                    Ok(true) => break,
                    Ok(false) | Err(_) => {
                        if !remote.is_host_active(origin_host) {
                            let _ = send_frame(r#"{"type":"gone"}"#.into());
                            break;
                        }
                        if !send_frame(r#"{"type":"reconnecting"}"#.into()) {
                            break;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        } => {}
    }
}

async fn stream<F>(
    client: &Client,
    remote: &Remote,
    origin_host: &str,
    id: &str,
    connection: &str,
    send_frame: &mut F,
) -> Result<bool, String>
where
    F: FnMut(String) -> bool,
{
    let hub = remote.hub().await?;
    if hub.host_id != origin_host {
        let _ = send_frame(r#"{"type":"gone"}"#.into());
        return Ok(true);
    }
    let mut url = hub
        .base
        .join(&format!("/v1/terminals/{id}/output"))
        .map_err(|err| err.to_string())?;
    url.query_pairs_mut().append_pair("connection", connection);
    let request = client
        .get(url)
        .bearer_auth(&hub.token)
        .header("accept", "text/event-stream");
    let request = client_headers(request);
    let response = tokio::time::timeout(Duration::from_secs(10), request.send())
        .await
        .map_err(|err| err.to_string())?
        .map_err(|err| err.without_url().to_string())?;
    if response.status() == StatusCode::NOT_FOUND {
        let _ = send_frame(r#"{"type":"gone"}"#.into());
        return Ok(true);
    }
    if response.status() == StatusCode::UNAUTHORIZED {
        remote.unauthorized(&hub).await;
        let _ = send_frame(r#"{"type":"gone"}"#.into());
        return Ok(true);
    }
    if !response.status().is_success() {
        return Ok(false);
    }
    #[derive(serde::Deserialize)]
    struct TerminalFrame {
        #[serde(rename = "type")]
        kind: Option<String>,
    }

    let mut events = response.bytes_stream().eventsource();
    while let Some(event) = events.next().await {
        let data = event.map_err(|err| err.to_string())?.data;
        let exited = serde_json::from_str::<TerminalFrame>(&data)
            .is_ok_and(|frame| frame.kind.as_deref() == Some("exit"));
        if !send_frame(data) || exited {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use axum::{
        Router,
        body::Body,
        extract::State,
        http::{StatusCode, header},
        response::Response,
        routing::get,
    };

    use super::*;

    fn test_client() -> Client {
        let _ = rustls::crypto::ring::default_provider().install_default();
        Client::builder().no_proxy().build().expect("test client")
    }

    #[test]
    fn relay_emits_gone_and_exits_on_host_switch_without_hitting_new_host() {
        tauri::async_runtime::block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let remote = Arc::new(Remote::from_dir(dir.path()));

            let (sse_tx, sse_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
            let sse_rx = Arc::new(tokio::sync::Mutex::new(Some(sse_rx)));
            let hub_a_hits = Arc::new(AtomicUsize::new(0));
            let hub_b_hits = Arc::new(AtomicUsize::new(0));

            let app_a = Router::new()
                .route(
                    "/v1/terminals/{id}/output",
                    get({
                        let hits = hub_a_hits.clone();
                        let sse_rx = sse_rx.clone();
                        move || async move {
                            hits.fetch_add(1, Ordering::SeqCst);
                            let rx = sse_rx.lock().await.take().expect("sse rx");
                            let stream = futures_util::stream::unfold(rx, |mut rx| async move {
                                rx.recv()
                                    .await
                                    .map(|chunk| (Ok::<_, std::convert::Infallible>(chunk), rx))
                            });
                            Response::builder()
                                .status(StatusCode::OK)
                                .header(header::CONTENT_TYPE, "text/event-stream")
                                .body(Body::from_stream(stream))
                                .unwrap()
                        }
                    }),
                )
                .with_state(());

            let app_b = Router::new()
                .route(
                    "/v1/terminals/{id}/output",
                    get(|State(hits): State<Arc<AtomicUsize>>| async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::NOT_FOUND
                    }),
                )
                .with_state(hub_b_hits.clone());

            let listener_a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port_a = listener_a.local_addr().unwrap().port();
            let server_a = tauri::async_runtime::spawn(async move {
                let _ = axum::serve(listener_a, app_a).await;
            });

            let listener_b = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port_b = listener_b.local_addr().unwrap().port();
            let server_b = tauri::async_runtime::spawn(async move {
                let _ = axum::serve(listener_b, app_b).await;
            });

            remote.add_test_host("host-a", port_a, "cad_token_a");
            remote.add_test_host("host-b", port_b, "cad_token_b");

            let client = test_client();
            let mut switch_rx = remote.subscribe_active_switch();
            let (frames_tx, mut frames_rx) = tokio::sync::mpsc::unbounded_channel();

            let relay_remote = remote.clone();
            let relay_handle = tauri::async_runtime::spawn(async move {
                run_terminal_relay(
                    &client,
                    &relay_remote,
                    "host-a",
                    &mut switch_rx,
                    "11111111-1111-1111-1111-111111111111",
                    "22222222-2222-2222-2222-222222222222",
                    |frame| frames_tx.send(frame).is_ok(),
                )
                .await;
            });

            sse_tx
                .send("data: {\"type\":\"data\",\"data\":\"hi\"}\n\n".to_owned())
                .unwrap();

            let first = tokio::time::timeout(Duration::from_secs(3), frames_rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(first, r#"{"type":"data","data":"hi"}"#);

            remote.switch_test_host(Some("host-b"));

            let second = tokio::time::timeout(Duration::from_secs(3), frames_rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(second, r#"{"type":"gone"}"#);

            tokio::time::timeout(Duration::from_secs(3), relay_handle)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(hub_a_hits.load(Ordering::SeqCst), 1);
            assert_eq!(hub_b_hits.load(Ordering::SeqCst), 0);

            // Also verify direct stream() guard if active hub already belongs to another host,
            // and relay exit when host disconnects (no active host).
            let mut direct_frames = Vec::new();
            let res = stream(
                &test_client(),
                &remote,
                "host-a",
                "11111111-1111-1111-1111-111111111111",
                "22222222-2222-2222-2222-222222222222",
                &mut |frame| {
                    direct_frames.push(frame);
                    true
                },
            )
            .await;
            assert_eq!(res, Ok(true));
            assert_eq!(direct_frames, vec![r#"{"type":"gone"}"#]);
            assert_eq!(hub_b_hits.load(Ordering::SeqCst), 0);

            remote.switch_test_host(None);
            let mut disc_rx = remote.subscribe_active_switch();
            let mut disc_frames = Vec::new();
            run_terminal_relay(
                &test_client(),
                &remote,
                "host-b",
                &mut disc_rx,
                "11111111-1111-1111-1111-111111111111",
                "22222222-2222-2222-2222-222222222222",
                |frame| {
                    disc_frames.push(frame);
                    true
                },
            )
            .await;
            assert_eq!(disc_frames, vec![r#"{"type":"gone"}"#]);

            server_a.abort();
            server_b.abort();
        });
    }
}
