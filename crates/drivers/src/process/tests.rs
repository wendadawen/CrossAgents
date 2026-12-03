use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use crossagents_core::EgressPolicy;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::env::{
    LOCAL_BYPASS, effective_proxy, loopback_no_proxy_env_both, merge_path_dirs, no_proxy_value,
};
use super::proxy_url::{parse_macos_scutil_proxy, parse_proxy_settings};
use super::net_probe::{
    DIRECT_HOSTS, bypass_env, client_hello, goes_direct, probe, reach_through, require_proxy,
};
use super::*;

    #[test]
    fn reads_the_windows_proxy_settings() {
        let reg =
            "\n    ProxyEnable    REG_DWORD    0x1\n    ProxyServer    REG_SZ    127.0.0.1:7890\n";
        assert_eq!(
            parse_proxy_settings(reg).as_deref(),
            Some("http://127.0.0.1:7890")
        );
        let split = "ProxyEnable REG_DWORD 0x1\nProxyServer REG_SZ http=p:80;https=s:443\n";
        assert_eq!(parse_proxy_settings(split).as_deref(), Some("http://s:443"));
        assert_eq!(
            parse_proxy_settings("ProxyEnable REG_DWORD 0x0\nProxyServer REG_SZ p:1\n"),
            None
        );
    }

    #[test]
    fn reads_the_macos_scutil_proxy_settings() {
        let https = "  HTTPSEnable : 1\n  HTTPSPort : 7890\n  HTTPSProxy : 127.0.0.1\n";
        assert_eq!(
            parse_macos_scutil_proxy(https).as_deref(),
            Some("http://127.0.0.1:7890")
        );
        let socks = "  HTTPSEnable : 0\n  SOCKSEnable : 1\n  SOCKSPort : 1080\n  SOCKSProxy : 127.0.0.1\n";
        assert_eq!(
            parse_macos_scutil_proxy(socks).as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
        assert_eq!(parse_macos_scutil_proxy("  HTTPSEnable : 0\n"), None);
    }

    #[test]
    fn reads_proxy_urls() {
        let parse = |raw: &str| ProxyUrl::parse(raw).map(|p| (p.host, p.port));
        assert_eq!(
            parse("http://127.0.0.1:7890"),
            Some(("127.0.0.1".into(), 7890))
        );
        assert_eq!(parse("127.0.0.1:7890"), Some(("127.0.0.1".into(), 7890)));
        assert_eq!(parse("socks5://10.0.0.1"), Some(("10.0.0.1".into(), 1080)));
        assert_eq!(
            parse("https://proxy.corp:8443/"),
            Some(("proxy.corp".into(), 8443))
        );
        assert_eq!(
            parse("http://user:pass@127.0.0.1:1080"),
            Some(("127.0.0.1".into(), 1080))
        );
        assert_eq!(parse("http://[::1]:7890"), Some(("::1".into(), 7890)));
        assert_eq!(parse(""), None);
        assert_eq!(parse("http://"), None);
    }

    #[test]
    fn loopback_always_bypasses_the_proxy() {
        assert_eq!(no_proxy_value(None), "localhost,127.0.0.1,::1");
        assert_eq!(
            no_proxy_value(Some("*.corp.example")),
            "localhost,127.0.0.1,::1,*.corp.example"
        );
        // A missing loopback form is added even when the inherited list has others: loopback
        // must never reach the proxy, whatever the person's own NO_PROXY says.
        assert_eq!(
            no_proxy_value(Some("localhost,10.0.0.0/8")),
            "127.0.0.1,::1,localhost,10.0.0.0/8"
        );
        // Every loopback form already listed: left alone rather than repeated.
        assert_eq!(
            no_proxy_value(Some("localhost,127.0.0.1,::1,10.0.0.0/8")),
            "localhost,127.0.0.1,::1,10.0.0.0/8"
        );
    }

    #[test]
    fn an_agents_own_proxy_wins_over_the_hubs() {
        let env = vec![("HTTPS_PROXY".to_owned(), "http://10.0.0.9:8080".to_owned())];
        assert_eq!(
            effective_proxy(&env).map(|proxy| proxy.url),
            Some("http://10.0.0.9:8080".to_owned())
        );
    }

    #[tokio::test]
    async fn a_dead_proxy_is_reported_before_a_cli_starts() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bound");
        let port = listener.local_addr().expect("address").port();
        let proxy = ProxyUrl::parse(&format!("http://127.0.0.1:{port}")).expect("parsed");
        assert!(probe(&proxy).await.is_ok());
        drop(listener);
        let err = probe(&proxy).await.expect_err("nothing listens there now");
        assert!(err.to_string().contains(&proxy.url), "{err}");
    }

    /// The length the TLS record at the front of `hello` announces, once its five-byte
    /// header is there.
    fn hello_record_len(hello: &[u8]) -> usize {
        match hello {
            [_, _, _, hi, lo, ..] => u16::from_be_bytes([*hi, *lo]) as usize,
            _ => 0,
        }
    }

    /// A listener standing in for a proxy: `answer` goes back once the `CONNECT` line has
    /// been read, then `payload` once the client's hello arrives. Without a payload the
    /// connection is dropped where a proxy with a dead route would leave it.
    ///
    /// It serves one connection after another: [`check_proxy`] first opens a port probe and
    /// only then the `CONNECT` the payload answers, so a single-accept stand-in would drop
    /// the second one.
    async fn fake_proxy(answer: &'static str, payload: Option<&'static [u8]>) -> ProxyUrl {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bound");
        let port = listener.local_addr().expect("address").port();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut seen = Vec::new();
                    let mut byte = [0u8; 1];
                    while !seen.ends_with(b"\r\n\r\n") {
                        if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                            return;
                        }
                        seen.push(byte[0]);
                    }
                    socket.write_all(answer.as_bytes()).await.expect("answered");
                    let Some(payload) = payload else {
                        return;
                    };
                    // Drain the whole hello first: closing with bytes still unread resets the
                    // connection on Windows, and the payload would be lost with it.
                    let mut hello = Vec::new();
                    let mut buffer = [0u8; 256];
                    while hello.len() < 5 || hello.len() < 5 + hello_record_len(&hello) {
                        let read = socket.read(&mut buffer).await.unwrap_or(0);
                        if read == 0 {
                            return;
                        }
                        hello.extend_from_slice(&buffer[..read]);
                    }
                    socket.write_all(payload).await.expect("payload");
                    let _ = socket.shutdown().await;
                });
            }
        });
        ProxyUrl::parse(&format!("http://127.0.0.1:{port}")).expect("parsed")
    }

    #[test]
    fn a_proxy_only_child_keeps_only_loopback_in_no_proxy() {
        // Whatever the hub inherited (its own NO_PROXY entries, a proxy or none at all),
        // a proxy_only child may bypass the proxy for loopback and nothing else.
        let env = [(
            crossagents_core::EGRESS_ENV.to_owned(),
            "proxy_only".to_owned(),
        )];
        let pairs = system_proxy_env_for(&env);
        let no_proxy: Vec<&str> = pairs
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("NO_PROXY"))
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(no_proxy.len(), 2, "{pairs:?}");
        assert!(no_proxy.iter().all(|v| *v == LOCAL_BYPASS), "{pairs:?}");
        assert_eq!(
            loopback_no_proxy_env_both(),
            vec![
                ("no_proxy".to_owned(), LOCAL_BYPASS.to_owned()),
                ("NO_PROXY".to_owned(), LOCAL_BYPASS.to_owned()),
            ]
        );
    }

    #[test]
    fn a_child_without_a_proxy_policy_keeps_the_inherited_no_proxy_merge() {
        // Unchanged for allow_direct and for sessions that name no policy.
        let direct = [(
            crossagents_core::EGRESS_ENV.to_owned(),
            "allow_direct".to_owned(),
        )];
        assert_eq!(system_proxy_env_for(&direct), system_proxy_env());
        assert_eq!(system_proxy_env_for(&[]), system_proxy_env());
    }

    #[tokio::test]
    async fn a_proxy_that_carries_tls_to_the_api_is_accepted() {
        let proxy = fake_proxy("HTTP/1.1 200 Connection established\r\n\r\n", Some(&[0x16])).await;
        let result = reach_through(&proxy, "api.example.test").await;
        assert!(result.is_ok(), "{result:?}");
    }

    #[tokio::test]
    async fn a_proxy_that_answers_connect_but_carries_nothing_is_reported() {
        // The failure that started this: `200 Connection established`, then silence.
        let proxy = fake_proxy("HTTP/1.1 200 Connection established\r\n\r\n", None).await;
        let err = reach_through(&proxy, "api.example.test")
            .await
            .expect_err("nothing came back");
        let message = err.to_string();
        assert!(message.contains("api.example.test"), "{message}");
        assert!(message.contains(&proxy.url), "{message}");
    }

    #[tokio::test]
    async fn a_proxy_that_refuses_connect_is_reported() {
        let proxy = fake_proxy("HTTP/1.1 403 Forbidden\r\n\r\n", None).await;
        let err = reach_through(&proxy, "api.example.test")
            .await
            .expect_err("refused");
        assert!(err.to_string().contains("403"), "{err}");
    }

    #[tokio::test]
    async fn a_proxy_only_account_refuses_the_direct_fallback() {
        let proxy = fake_proxy("HTTP/1.1 403 Forbidden\r\n\r\n", None).await;
        let env = [("HTTPS_PROXY".to_owned(), proxy.url.clone())];
        let host = "proxy-only.example.test";
        let err = check_proxy(&env, Some(host), EgressPolicy::ProxyOnly)
            .await
            .expect_err("proxy_only never falls back");
        let message = err.to_string();
        assert!(message.contains(host), "{message}");
        assert!(message.contains("allow_direct"), "{message}");
        assert!(message.contains("protect this account"), "{message}");
        // Nothing was remembered that would send a later launch straight out.
        assert!(!goes_direct(host), "DIRECT_HOSTS must stay untouched");
    }

    #[test]
    fn proxy_only_refuses_when_no_proxy_is_configured() {
        let err = require_proxy(None, EgressPolicy::ProxyOnly).err().unwrap();
        let message = err.to_string();
        assert!(message.contains("no proxy is configured"), "{message}");
        assert!(message.contains("HTTPS_PROXY"), "{message}");
        assert!(message.contains("egress_by_account"), "{message}");
        assert!(require_proxy(None, EgressPolicy::AllowDirect).is_ok());
    }

    #[tokio::test]
    async fn echo_uses_the_selected_proxy_and_never_contacts_the_echo_directly() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let proxy = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).await.unwrap();
            assert!(
                String::from_utf8_lossy(&buf[..n])
                    .starts_with("GET http://echo.invalid/ip HTTP/1.0")
            );
            stream
                .write_all(b"HTTP/1.0 200 OK\r\n\r\n192.0.2.1")
                .await
                .unwrap();
        });
        assert_eq!(
            proxy_echo("http://echo.invalid/ip", &proxy)
                .await
                .as_deref(),
            Some("192.0.2.1")
        );
        server.await.unwrap();
        assert_eq!(proxy_echo("https://echo.invalid/ip", &proxy).await, None);
    }

    #[tokio::test]
    async fn a_remembered_direct_host_is_skipped_only_when_allowed() {
        let host = "fast-path.example.test";
        DIRECT_HOSTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(host.to_owned(), std::time::Instant::now());
        let carried = "HTTP/1.1 200 Connection established\r\n\r\n";
        let allowed = fake_proxy(carried, Some(&[0x16])).await;
        let env = [("HTTPS_PROXY".to_owned(), allowed.url.clone())];
        let extra = check_proxy(&env, Some(host), EgressPolicy::AllowDirect)
            .await
            .expect("the fast path bypasses the proxy");
        assert!(
            extra.iter().any(|(_, value)| value.contains(host)),
            "{extra:?}"
        );
        // proxy_only does not take the fast path: the proxy carries the traffic, so the
        // session runs through it and no direct exemption is handed out.
        let only = fake_proxy(carried, Some(&[0x16])).await;
        let env = [("HTTPS_PROXY".to_owned(), only.url.clone())];
        let extra = check_proxy(&env, Some(host), EgressPolicy::ProxyOnly)
            .await
            .expect("the proxy carries it");
        assert!(extra.is_empty(), "{extra:?}");
    }

    #[test]
    fn a_host_reached_directly_is_added_to_no_proxy() {
        let env = [("NO_PROXY".to_owned(), "localhost,127.0.0.1".to_owned())];
        assert_eq!(
            bypass_env(&env, "www.codebuddy.ai"),
            [
                (
                    "NO_PROXY".to_owned(),
                    "localhost,127.0.0.1,codebuddy.ai".to_owned()
                ),
                (
                    "no_proxy".to_owned(),
                    "localhost,127.0.0.1,codebuddy.ai".to_owned()
                ),
            ]
        );
        let env = [("NO_PROXY".to_owned(), "localhost,codebuddy.ai".to_owned())];
        assert_eq!(
            bypass_env(&env, "www.codebuddy.ai")[0].1,
            "localhost,codebuddy.ai"
        );
    }

    /// Live: a proxy at 127.0.0.1:7890 whose route to the host is dead, and a host that
    /// answers directly. Run by hand with `--ignored` on a machine set up that way.
    #[tokio::test]
    #[ignore]
    async fn a_dead_proxy_route_falls_back_to_direct() {
        let env = [("HTTPS_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned())];
        let extra = check_proxy(&env, Some("www.codebuddy.ai"), EgressPolicy::AllowDirect)
            .await
            .expect("falls back to direct");
        assert!(
            extra
                .iter()
                .any(|(_, value)| value.contains("codebuddy.ai")),
            "{extra:?}"
        );
    }

    #[test]
    fn the_hello_names_the_host_and_is_well_formed() {
        let hello = client_hello("api.example.test");
        assert_eq!(&hello[..3], &[0x16, 0x03, 0x01]);
        let record = u16::from_be_bytes([hello[3], hello[4]]) as usize;
        assert_eq!(record, hello.len() - 5);
        assert_eq!(hello[5], 0x01); // ClientHello
        let handshake = u32::from_be_bytes([0, hello[6], hello[7], hello[8]]) as usize;
        assert_eq!(handshake, record - 4);
        assert!(
            hello
                .windows(16)
                .any(|window| window == b"api.example.test")
        );
    }

    #[cfg(windows)]
    #[test]
    fn hide_console_preloads_the_node_windows_hide_patch() {
        let Some(script) = super::spawn::node_windows_hide_script() else {
            return;
        };
        assert!(script.is_file());
        let mut cmd = tokio::process::Command::new("node");
        cmd.env("NODE_OPTIONS", "--max-old-space-size=4096");
        hide_console(&mut cmd);
        hide_console(&mut cmd);
        let opts = cmd
            .as_std()
            .get_envs()
            .find(|(k, _)| *k == "NODE_OPTIONS")
            .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
            .expect("NODE_OPTIONS set");
        let flag = format!("--require={}", script.display());
        assert!(opts.starts_with("--max-old-space-size=4096 "), "{opts}");
        assert_eq!(opts.matches(&flag).count(), 1, "{opts}");
    }

    #[test]
    fn explicit_proxy_sets_both_cases_and_strict_loopback_no_proxy() {
        assert!(!is_explicit_proxy_url(None));
        assert!(!is_explicit_proxy_url(Some("")));
        assert!(!is_explicit_proxy_url(Some("direct")));
        assert!(is_explicit_proxy_url(Some("127.0.0.1:7890")));
        assert!(is_explicit_proxy_url(Some("socks5://127.0.0.1:1080")));

        let env = explicit_proxy_env(Some("127.0.0.1:7890"));
        for key in [
            "https_proxy",
            "http_proxy",
            "all_proxy",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
        ] {
            assert!(
                env.iter()
                    .any(|(k, v)| k == key && v == "http://127.0.0.1:7890"),
                "missing {key} in {env:?}"
            );
        }
        assert!(
            env.iter()
                .any(|(k, v)| k == "NO_PROXY" && v == "localhost,127.0.0.1,::1"),
            "{env:?}"
        );
        assert!(
            env.iter()
                .any(|(k, v)| k == "no_proxy" && v == "localhost,127.0.0.1,::1"),
            "{env:?}"
        );
    }

    #[test]
    fn direct_proxy_clears_all_six_keys_and_sets_both_no_proxy_wildcards() {
        let env = explicit_proxy_env(Some("direct"));
        for key in [
            "https_proxy",
            "http_proxy",
            "all_proxy",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
        ] {
            assert!(
                env.iter().any(|(k, v)| k == key && v.is_empty()),
                "missing clear marker for {key} in {env:?}"
            );
        }
        assert!(
            env.iter().any(|(k, v)| k == "NO_PROXY" && v == "*"),
            "{env:?}"
        );
        assert!(
            env.iter().any(|(k, v)| k == "no_proxy" && v == "*"),
            "{env:?}"
        );
    }

    #[test]
    fn authenticated_proxy_urls_normalize_and_redact() {
        assert_eq!(
            normalize_proxy_url("user-vendor:secret123@sfoproxy.example.test:18080").as_deref(),
            Some("http://user-vendor:secret123@sfoproxy.example.test:18080")
        );
        assert_eq!(
            normalize_proxy_url("socks5://alice:p@ss@127.0.0.1:1080").as_deref(),
            Some("socks5://alice:p@ss@127.0.0.1:1080")
        );
        assert_eq!(
            normalize_proxy_url("http://bad\r\nuser:pass@127.0.0.1:8080"),
            None
        );
        assert_eq!(
            redact_proxy_url("http://user-vendor:secret123@sfoproxy.example.test:18080"),
            "http://user-vendor:***@sfoproxy.example.test:18080"
        );
        assert_eq!(
            redact_proxy_url("user-vendor:secret123@sfoproxy.example.test:18080"),
            "http://user-vendor:***@sfoproxy.example.test:18080"
        );
        assert_eq!(redact_proxy_url("direct"), "direct");
        assert_eq!(
            proxy_auth_header(Some("alice:wonderland")),
            "Proxy-Authorization: Basic YWxpY2U6d29uZGVybGFuZA==\r\n"
        );
        assert_eq!(
            proxy_auth_header(Some("alice%40org:p%3Ass")),
            format!(
                "Proxy-Authorization: Basic {}\r\n",
                STANDARD.encode(b"alice@org:p:ss")
            )
        );
        assert!(is_socks_proxy_url("socks5://127.0.0.1:1080"));
        assert!(is_socks_proxy_url("socks5h://user:pass@example.com:31080"));
        assert!(!is_socks_proxy_url("http://127.0.0.1:7890"));
        assert!(!is_socks_proxy_url("direct"));
    }

    #[tokio::test]
    async fn authenticated_http_proxy_echo_and_redacted_errors() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let proxy = format!("alice:secret-pw@{addr}");
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(
                req.contains("Proxy-Authorization: Basic YWxpY2U6c2VjcmV0LXB3\r\n"),
                "{req}"
            );
            stream
                .write_all(b"HTTP/1.0 200 OK\r\n\r\n198.51.100.2")
                .await
                .unwrap();
        });
        assert_eq!(
            proxy_echo("http://echo.invalid/ip", &proxy)
                .await
                .as_deref(),
            Some("198.51.100.2")
        );
        server.await.unwrap();

        let parsed = ProxyUrl::parse(&format!("http://alice:secret-pw@127.0.0.1:{}", addr.port()))
            .expect("parsed");
        let err = probe(&parsed).await.expect_err("port now closed");
        let msg = err.to_string();
        assert!(!msg.contains("secret-pw"), "password leaked: {msg}");
        assert!(msg.contains("alice:***@127.0.0.1:"), "{msg}");
    }

    #[tokio::test]
    async fn authenticated_socks5_candidate_echo_speaks_rfc1929() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let proxy = format!("socks5://bob:s3cr3t@{addr}");
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut greet = [0u8; 4];
            stream.read_exact(&mut greet).await.unwrap();
            assert_eq!(greet, [0x05, 0x02, 0x00, 0x02]);
            stream.write_all(&[0x05, 0x02]).await.unwrap();
            let mut auth = [0u8; 2];
            stream.read_exact(&mut auth).await.unwrap();
            assert_eq!(auth[0], 0x01);
            let mut user = vec![0u8; usize::from(auth[1])];
            stream.read_exact(&mut user).await.unwrap();
            assert_eq!(user, b"bob");
            let mut plen = [0u8; 1];
            stream.read_exact(&mut plen).await.unwrap();
            let mut pass = vec![0u8; usize::from(plen[0])];
            stream.read_exact(&mut pass).await.unwrap();
            assert_eq!(pass, b"s3cr3t");
            stream.write_all(&[0x01, 0x00]).await.unwrap();

            let mut head = [0u8; 5];
            stream.read_exact(&mut head).await.unwrap();
            let mut rest = vec![0u8; usize::from(head[4]) + 2];
            stream.read_exact(&mut rest).await.unwrap();
            stream
                .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 80])
                .await
                .unwrap();

            let mut req = [0u8; 512];
            let n = stream.read(&mut req).await.unwrap();
            assert!(String::from_utf8_lossy(&req[..n]).starts_with("GET /ip "));
            stream
                .write_all(b"HTTP/1.0 200 OK\r\n\r\n203.0.113.9")
                .await
                .unwrap();
        });
        assert_eq!(
            candidate_echo("http://echo.invalid/ip", Some(&proxy))
                .await
                .as_deref(),
            Some("203.0.113.9")
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn proxy_echo_supports_authenticated_socks5_and_rejects_direct() {
        assert_eq!(proxy_echo("http://echo.invalid/ip", "direct").await, None);
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let proxy = format!("socks5://bob:s3cr3t@{addr}");
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut greet = [0u8; 4];
            stream.read_exact(&mut greet).await.unwrap();
            stream.write_all(&[0x05, 0x02]).await.unwrap();
            let mut auth = [0u8; 2];
            stream.read_exact(&mut auth).await.unwrap();
            let mut creds = vec![0u8; usize::from(auth[1]) + 1];
            stream.read_exact(&mut creds).await.unwrap();
            let mut pass = vec![0u8; usize::from(*creds.last().unwrap())];
            stream.read_exact(&mut pass).await.unwrap();
            stream.write_all(&[0x01, 0x00]).await.unwrap();
            let mut req = [0u8; 4];
            stream.read_exact(&mut req).await.unwrap();
            // 198.51.100.77 should be encoded with ATYP=0x01 (IPv4 literal), not 0x03!
            assert_eq!(req, [0x05, 0x01, 0x00, 0x01]);
            let mut dst = [0u8; 6];
            stream.read_exact(&mut dst).await.unwrap();
            assert_eq!(&dst[..4], &[198, 51, 100, 77]);
            assert_eq!(u16::from_be_bytes([dst[4], dst[5]]), 80);
            stream
                .write_all(b"\x05\x00\x00\x01\x7f\x00\x00\x01\x00\x50")
                .await
                .unwrap();
            let mut http_req = [0u8; 512];
            let n = stream.read(&mut http_req).await.unwrap();
            assert!(String::from_utf8_lossy(&http_req[..n]).starts_with("GET /ip "));
            stream
                .write_all(b"HTTP/1.0 200 OK\r\n\r\n203.0.113.42")
                .await
                .unwrap();
        });
        assert_eq!(
            proxy_echo("http://198.51.100.77/ip", &proxy)
                .await
                .as_deref(),
            Some("203.0.113.42")
        );
        server.await.unwrap();
    }

    #[test]
    fn hardens_proxy_parsing_redaction_env_precedence_and_windows_socks() {
        // Passwords containing `/`, `?`, `#`, `@` parse cleanly and redact without leaking prefix.
        let tricky = "http://user:p/a?s#s@proxy.example.test:18080";
        assert_eq!(normalize_proxy_url(tricky).as_deref(), Some(tricky));
        assert_eq!(
            redact_proxy_url(tricky),
            "http://user:***@proxy.example.test:18080"
        );

        // Invalid or out-of-range ports and bare schemeless/portless words are rejected.
        assert_eq!(normalize_proxy_url("http://proxy.local:99999"), None);
        assert_eq!(normalize_proxy_url("http://proxy.local:0"), None);
        assert_eq!(normalize_proxy_url("http://proxy.local:"), None);
        assert_eq!(normalize_proxy_url("http://2001:db8::1"), None);
        assert_eq!(normalize_proxy_url("not-a-valid-proxy"), None);
        assert_eq!(normalize_proxy_url("directx"), None);
        assert_eq!(
            normalize_proxy_url("socks5://[::1]:1080").as_deref(),
            Some("socks5://[::1]:1080")
        );

        // `no_proxy_value` fills missing loopback entries even when `localhost` is present.
        assert_eq!(
            no_proxy_value(Some("localhost,internal.corp")),
            "127.0.0.1,::1,localhost,internal.corp"
        );

        // Overrides beat any inherited casing, and partial empty keys do not wipe explicit keys.
        let env = vec![
            ("Http_Proxy".to_owned(), String::new()),
            (
                "https_proxy".to_owned(),
                "socks5://127.0.0.1:31080".to_owned(),
            ),
        ];
        assert_eq!(
            effective_proxy_url(&env).as_deref(),
            Some("socks5://127.0.0.1:31080")
        );
        // Mixed-case empty override clears earlier value on the same logical key.
        let cleared = vec![
            ("Http_Proxy".to_owned(), "http://127.0.0.1:7890".to_owned()),
            ("HTTP_PROXY".to_owned(), String::new()),
        ];
        assert_eq!(effective_proxy(&cleared).map(|p| p.url), None);

        // Windows `socks=` scheme fallback.
        let reg = "ProxyEnable REG_DWORD 0x1\nProxyServer REG_SZ socks=127.0.0.1:10808\n";
        assert_eq!(
            parse_proxy_settings(reg).as_deref(),
            Some("socks5://127.0.0.1:10808")
        );
    }

    #[test]
    fn path_with_program_dir_appends_a_program_dir_that_is_not_on_path_only() {
        let rustup = Path::new("/Users/demo/.cargo/bin/cargo");
        let joined = path_with_program_dir(Some(OsStr::new("/usr/bin:/bin")), rustup);
        assert_eq!(joined, OsStr::new("/usr/bin:/bin:/Users/demo/.cargo/bin"));

        // Already on PATH: unchanged.
        let on_path = Path::new("/usr/bin/cargo");
        let joined = path_with_program_dir(Some(OsStr::new("/usr/bin:/bin")), on_path);
        assert_eq!(joined, OsStr::new("/usr/bin:/bin"));

        // No PATH at all: just the program's directory.
        let joined = path_with_program_dir(None, rustup);
        assert_eq!(joined, OsStr::new("/Users/demo/.cargo/bin"));

        // Windows-style case-insensitive deduplication vs Unix case-sensitive distinction.
        let mixed_case = Path::new("/Usr/Bin/cargo");
        let case_insensitive = super::env::path_with_program_dir_with(
            Some(OsStr::new("/usr/bin:/bin")),
            mixed_case,
            true,
        );
        let deduped: Vec<PathBuf> = std::env::split_paths(&case_insensitive).collect();
        assert_eq!(deduped, vec![PathBuf::from("/usr/bin"), PathBuf::from("/bin")]);

        #[cfg(windows)]
        {
            let win_program = Path::new(r"C:\Users\Demo\.cargo\bin\cargo.exe");
            let win_joined = path_with_program_dir(
                Some(OsStr::new(r"c:\users\demo\.cargo\bin;C:\Windows\System32")),
                win_program,
            );
            let win_dirs: Vec<PathBuf> = std::env::split_paths(&win_joined).collect();
            assert_eq!(
                win_dirs,
                vec![
                    PathBuf::from(r"c:\users\demo\.cargo\bin"),
                    PathBuf::from(r"C:\Windows\System32"),
                ]
            );
        }
    }

    #[test]
    fn merge_path_dirs_prepends_program_parent_and_dedups_extra() {
        let joined = merge_path_dirs(
            Some(Path::new("/Users/demo/.nvm/versions/node/v22.22.2/bin/codebuddy")),
            Some(OsStr::new("/usr/bin:/bin")),
            &[
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/Users/demo/.nvm/versions/node/v22.22.2/bin"),
            ],
        );
        let dirs: Vec<PathBuf> = std::env::split_paths(&joined).collect();
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/Users/demo/.nvm/versions/node/v22.22.2/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
                PathBuf::from("/opt/homebrew/bin"),
            ]
        );

        // Bare command names (`parent()` == `""`) must not inject an empty PATH segment.
        let bare = merge_path_dirs(
            Some(Path::new("codebuddy")),
            Some(OsStr::new("/usr/bin")),
            &[PathBuf::from("/opt/homebrew/bin")],
        );
        let bare_dirs: Vec<PathBuf> = std::env::split_paths(&bare).collect();
        assert_eq!(
            bare_dirs,
            vec![
                PathBuf::from("/usr/bin"),
                PathBuf::from("/opt/homebrew/bin")
            ]
        );
    }

    #[tokio::test]
    async fn output_with_timeout_kills_process_tree_and_reaps_child() {
        let dir = tempfile::tempdir().unwrap();
        let pids_path = dir.path().join("pids.txt");
        let mut cmd = if cfg!(windows) {
            let script = dir.path().join("hang.ps1");
            std::fs::write(
                &script,
                format!(
                    "$child = Start-Process -FilePath powershell -ArgumentList '-NoProfile','-Command','Start-Sleep -Seconds 30' -PassThru -WindowStyle Hidden\n\
                     Set-Content -Path '{}' -Value \"$PID $($child.Id)\"\n\
                     Start-Sleep -Seconds 30\n",
                    pids_path.display()
                ),
            )
            .unwrap();
            let script_arg = script.display().to_string();
            let mut c = tokio::process::Command::new("powershell");
            c.args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                &script_arg,
            ]);
            c
        } else {
            let script = dir.path().join("hang.sh");
            std::fs::write(
                &script,
                format!(
                    "sleep 30 &\nchild=$!\nprintf '%s %s\\n' \"$$\" \"$child\" > '{}'\nwait\n",
                    pids_path.display()
                ),
            )
            .unwrap();
            let mut c = tokio::process::Command::new("sh");
            c.arg(&script);
            c
        };
        cmd.stdin(std::process::Stdio::null());

        let result = output_with_timeout(&mut cmd, std::time::Duration::from_millis(500)).await;
        assert!(matches!(result, Err(TimedOutputError::TimedOut)), "{result:?}");

        let pids_text = std::fs::read_to_string(&pids_path).unwrap_or_default();
        let pids: Vec<&str> = pids_text.split_whitespace().collect();
        assert_eq!(pids.len(), 2, "expected parent and child pids, got: {pids_text:?}");

        #[cfg(unix)]
        for pid in pids {
            let alive = std::process::Command::new("kill")
                .args(["-0", pid])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            assert!(!alive, "pid {pid} must be killed and reaped");
        }
    }

    #[test]
    fn resolve_egress_honors_env_account_and_proxy_presence() {
        let proxy_env = [("HTTPS_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned())];
        let direct_env = [
            ("HTTPS_PROXY".to_owned(), String::new()),
            ("NO_PROXY".to_owned(), "*".to_owned()),
        ];
        // Env marker wins over account override and provider default.
        let forced_direct = [
            (crossagents_core::EGRESS_ENV.to_owned(), "allow_direct".to_owned()),
            ("HTTPS_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned()),
        ];
        assert_eq!(
            resolve_egress(&forced_direct, Some(EgressPolicy::ProxyOnly), "claude"),
            EgressPolicy::AllowDirect
        );
        // Explicit account_egress wins when env marker is absent, even without a proxy.
        assert_eq!(
            resolve_egress(&direct_env, Some(EgressPolicy::ProxyOnly), "cursor"),
            EgressPolicy::ProxyOnly
        );
        // With an active proxy and no overrides, provider default applies.
        assert_eq!(resolve_egress(&proxy_env, None, "claude"), EgressPolicy::ProxyOnly);
        assert_eq!(resolve_egress(&proxy_env, None, "cursor"), EgressPolicy::AllowDirect);
        // With explicit direct (no proxy) and no overrides, direct is allowed.
        assert_eq!(resolve_egress(&direct_env, None, "antigravity"), EgressPolicy::AllowDirect);
    }

    #[test]
    fn strip_account_env_removes_multi_account_vars_and_keeps_machine_login_vars() {
        let mut cmd = tokio::process::Command::new("echo");
        super::env::strip_account_env_among(
            &mut cmd,
            [
                "ANTHROPIC_API_KEY",
                "CLAUDE_CONFIG_DIR",
                "OPENAI_API_KEY",
                "CODEX_HOME",
                "QODER_CONFIG_DIR",
                "CROSSAGENTS_RELAY_KEY",
                "CURSOR_API_KEY",
                "CURSOR_AUTH_TOKEN",
                "CURSOR_DATA_DIR",
                "CODEBUDDY_API_KEY",
                "PATH",
            ]
            .into_iter()
            .map(str::to_owned),
        );
        let envs: std::collections::BTreeMap<String, Option<String>> = cmd
            .as_std()
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        for scrubbed in [
            "ANTHROPIC_API_KEY",
            "CLAUDE_CONFIG_DIR",
            "OPENAI_API_KEY",
            "CODEX_HOME",
            "QODER_CONFIG_DIR",
            "CROSSAGENTS_RELAY_KEY",
        ] {
            assert_eq!(envs.get(scrubbed), Some(&None), "{scrubbed} must be removed");
        }
        for kept in [
            "CURSOR_API_KEY",
            "CURSOR_AUTH_TOKEN",
            "CURSOR_DATA_DIR",
            "CODEBUDDY_API_KEY",
            "PATH",
        ] {
            assert_eq!(envs.get(kept), None, "{kept} must stay untouched");
        }
    }
