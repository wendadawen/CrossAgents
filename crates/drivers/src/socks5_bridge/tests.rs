use super::*;

#[tokio::test]
async fn socks4_upstream_fails_closed_instead_of_reaching_the_cli_unbridged() {
    // Accepted by `normalize_proxy_url`, but the gateway cannot speak it: the session must
    // fail rather than pass the URL to a CLI that may go direct when it does not know it.
    for raw in ["socks4://127.0.0.1:1080", "socks4a://127.0.0.1:1080"] {
        let err = resolve_cli_proxy(raw).await.expect_err(raw);
        assert!(err.to_string().contains("SOCKS4"), "{err}");
    }
    let mut env = vec![
        (
            "HTTPS_PROXY".to_owned(),
            "socks4://user:pw-secret@127.0.0.1:1080".to_owned(),
        ),
        (
            "HTTP_PROXY".to_owned(),
            "socks4://user:pw-secret@127.0.0.1:1080".to_owned(),
        ),
    ];
    let err = rewrite_proxy_env(&mut env)
        .await
        .expect_err("socks4 env must not pass");
    assert!(!err.to_string().contains("pw-secret"), "{err}");
    // The supported schemes keep their behaviour: http passes through, socks5 is bridged.
    assert_eq!(
        resolve_cli_proxy("http://127.0.0.1:7890").await.unwrap(),
        "http://127.0.0.1:7890"
    );
    assert!(
        resolve_cli_proxy("socks5://127.0.0.1:1080")
            .await
            .unwrap()
            .starts_with("http://ca:")
    );
}

#[tokio::test]
async fn connect_relays_through_authenticated_socks5_and_rejects_bad_auth() {
    // 1. Mock upstream SOCKS5 server validating RFC 1929 auth ("bob"/"s3cr3t") and target.
    let socks_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let socks_addr = socks_listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = socks_listener.accept().await.unwrap();
        let mut greet = [0u8; 4];
        stream.read_exact(&mut greet).await.unwrap();
        assert_eq!(greet, [0x05, 0x02, 0x00, 0x02]);
        stream.write_all(&[0x05, 0x02]).await.unwrap();

        let mut auth_head = [0u8; 2];
        stream.read_exact(&mut auth_head).await.unwrap();
        assert_eq!(auth_head[0], 0x01);
        let mut user = vec![0u8; usize::from(auth_head[1])];
        stream.read_exact(&mut user).await.unwrap();
        assert_eq!(user, b"bob");
        let mut plen = [0u8; 1];
        stream.read_exact(&mut plen).await.unwrap();
        let mut pass = vec![0u8; usize::from(plen[0])];
        stream.read_exact(&mut pass).await.unwrap();
        assert_eq!(pass, b"s3cr3t");
        stream.write_all(&[0x01, 0x00]).await.unwrap();

        let mut req_head = [0u8; 5];
        stream.read_exact(&mut req_head).await.unwrap();
        assert_eq!(&req_head[..4], &[0x05, 0x01, 0x00, 0x03]);
        let mut host = vec![0u8; usize::from(req_head[4])];
        stream.read_exact(&mut host).await.unwrap();
        assert_eq!(host, b"api.anthropic.com");
        let mut port_buf = [0u8; 2];
        stream.read_exact(&mut port_buf).await.unwrap();
        assert_eq!(u16::from_be_bytes(port_buf), 443);

        stream
            .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 80])
            .await
            .unwrap();

        let mut ping = [0u8; 4];
        stream.read_exact(&mut ping).await.unwrap();
        assert_eq!(&ping, b"PING");
        stream.write_all(b"PONG").await.unwrap();
    });

    let bridge_url = resolve_cli_proxy(&format!("socks5://bob:s3cr3t@{socks_addr}"))
        .await
        .unwrap();
    let parsed_bridge = ProxyUrl::parse(&bridge_url).unwrap();
    assert_eq!(parsed_bridge.scheme, "http");
    assert_eq!(parsed_bridge.host, "127.0.0.1");
    let auth_hdr = format!(
        "Basic {}",
        STANDARD.encode(parsed_bridge.auth.as_deref().unwrap())
    );

    // Calling again with identical SOCKS5 URL reuses the same loopback listener.
    assert_eq!(
        resolve_cli_proxy(&format!("socks5://bob:s3cr3t@{socks_addr}"))
            .await
            .unwrap(),
        bridge_url
    );

    // Missing Proxy-Authorization must receive 407 before touching upstream.
    let mut unauth = TcpStream::connect(("127.0.0.1", parsed_bridge.port))
        .await
        .unwrap();
    unauth
        .write_all(b"CONNECT api.anthropic.com:443 HTTP/1.1\r\nHost: api.anthropic.com:443\r\n\r\n")
        .await
        .unwrap();
    let mut reply = [0u8; 256];
    let n = unauth.read(&mut reply).await.unwrap();
    assert!(
        String::from_utf8_lossy(&reply[..n]).starts_with("HTTP/1.1 407 "),
        "{}",
        String::from_utf8_lossy(&reply[..n])
    );

    // Authorized CONNECT tunnels bidirectionally through the SOCKS5 upstream.
    let mut client = TcpStream::connect(("127.0.0.1", parsed_bridge.port))
        .await
        .unwrap();
    let req = format!(
        "CONNECT api.anthropic.com:443 HTTP/1.1\r\n\
         Host: api.anthropic.com:443\r\n\
         Proxy-Authorization: {auth_hdr}\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut ok_buf = [0u8; 128];
    let mut total = 0;
    while find_header_end(&ok_buf[..total]).is_none() {
        let read_n = client.read(&mut ok_buf[total..]).await.unwrap();
        assert!(read_n > 0);
        total += read_n;
    }
    assert!(
        String::from_utf8_lossy(&ok_buf[..total])
            .starts_with("HTTP/1.1 200 Connection Established")
    );

    client.write_all(b"PING").await.unwrap();
    let mut pong = [0u8; 4];
    client.read_exact(&mut pong).await.unwrap();
    assert_eq!(&pong, b"PONG");
    server.await.unwrap();
}

#[tokio::test]
async fn rewrite_proxy_env_bridges_socks_and_preserves_direct_and_http() {
    let mut env = vec![
        (
            "HTTPS_PROXY".to_owned(),
            "socks5://user:pass@127.0.0.1:31080".to_owned(),
        ),
        (
            "ALL_PROXY".to_owned(),
            "socks5://user:pass@127.0.0.1:31080".to_owned(),
        ),
        ("NO_PROXY".to_owned(), "localhost,127.0.0.1,::1".to_owned()),
    ];
    rewrite_proxy_env(&mut env).await.unwrap();
    assert!(env[0].1.starts_with("http://ca:"));
    assert_eq!(env[0].1, env[1].1);

    let mut http_env = vec![("HTTPS_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned())];
    rewrite_proxy_env(&mut http_env).await.unwrap();
    assert_eq!(http_env[0].1, "http://127.0.0.1:7890");

    let mut direct_env = vec![
        ("HTTPS_PROXY".to_owned(), String::new()),
        ("NO_PROXY".to_owned(), "*".to_owned()),
    ];
    rewrite_proxy_env(&mut direct_env).await.unwrap();
    assert!(direct_env[0].1.is_empty());
    assert_eq!(direct_env[1].1, "*");

    // Shadowed system socks5:// followed by an explicit local HTTP proxy compacts the
    // shadowed entry away instead of spinning up a SOCKS5 bridge.
    let mut shadowed_env = vec![
        ("HTTPS_PROXY".to_owned(), "socks5://127.0.0.1:1".to_owned()),
        ("HTTPS_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned()),
    ];
    rewrite_proxy_env(&mut shadowed_env).await.unwrap();
    assert_eq!(shadowed_env.len(), 1);
    assert_eq!(shadowed_env[0].1, "http://127.0.0.1:7890");
}

#[tokio::test]
async fn authenticated_http_upstream_is_bridged_and_hides_real_password() {
    let upstream = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let up_addr = upstream.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut stream, _) = upstream.accept().await.unwrap();
        let mut req = [0u8; 1024];
        let n = stream.read(&mut req).await.unwrap();
        let text = String::from_utf8_lossy(&req[..n]);
        let expected = format!(
            "Proxy-Authorization: Basic {}\r\n",
            STANDARD.encode(b"alice:top-secret")
        );
        assert!(
            text.starts_with("CONNECT api.openai.com:443 HTTP/1.1"),
            "{text}"
        );
        assert!(text.contains(&expected), "{text}");
        stream
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .unwrap();
        let mut ping = [0u8; 4];
        stream.read_exact(&mut ping).await.unwrap();
        assert_eq!(&ping, b"PING");
        stream.write_all(b"PONG").await.unwrap();
    });

    let bridge_url = resolve_cli_proxy(&format!("http://alice:top-secret@{up_addr}"))
        .await
        .unwrap();
    assert!(bridge_url.starts_with("http://ca:"), "{bridge_url}");
    assert!(!bridge_url.contains("top-secret"));
    let parsed = ProxyUrl::parse(&bridge_url).unwrap();
    let auth_hdr = format!("basic {}", STANDARD.encode(parsed.auth.as_deref().unwrap()));

    let mut client = TcpStream::connect(("127.0.0.1", parsed.port))
        .await
        .unwrap();
    let req = format!(
        "CONNECT api.openai.com:443 HTTP/1.1\r\nHost: api.openai.com:443\r\nProxy-Authorization: {auth_hdr}\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut ok_buf = [0u8; 128];
    let mut total = 0;
    while find_header_end(&ok_buf[..total]).is_none() {
        total += client.read(&mut ok_buf[total..]).await.unwrap();
    }
    assert!(String::from_utf8_lossy(&ok_buf[..total]).starts_with("HTTP/1.1 200"));
    client.write_all(b"PING").await.unwrap();
    let mut pong = [0u8; 4];
    client.read_exact(&mut pong).await.unwrap();
    assert_eq!(&pong, b"PONG");
    server.await.unwrap();
}

#[tokio::test]
async fn https_absolute_uri_over_socks5_returns_501_and_schemes_share_listener() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let a = resolve_cli_proxy(&format!("socks5://u:p@{addr}"))
        .await
        .unwrap();
    let b = resolve_cli_proxy(&format!("socks5h://u:p@{addr}"))
        .await
        .unwrap();
    assert_eq!(a, b);

    let parsed = ProxyUrl::parse(&a).unwrap();
    let auth_hdr = format!("Basic {}", STANDARD.encode(parsed.auth.as_deref().unwrap()));
    let mut client = TcpStream::connect(("127.0.0.1", parsed.port))
        .await
        .unwrap();
    let req = format!(
        "GET https://203.107.1.1/183012/ss HTTP/1.1\r\nHost: 203.107.1.1\r\nProxy-Authorization: {auth_hdr}\r\n\r\n"
    );
    client.write_all(req.as_bytes()).await.unwrap();
    let mut resp = [0u8; 128];
    let n = client.read(&mut resp).await.unwrap();
    assert!(
        String::from_utf8_lossy(&resp[..n]).starts_with("HTTP/1.1 501"),
        "{}",
        String::from_utf8_lossy(&resp[..n])
    );
}

#[test]
fn parse_host_port_rejects_port_zero() {
    assert_eq!(parse_host_port("example.com:0", 80), None);
    assert_eq!(parse_host_port("[::1]:0", 443), None);
    assert_eq!(
        parse_http_forward_target("http://example.com:0/path", None),
        None
    );
    assert_eq!(
        parse_host_port("example.com:443", 80),
        Some(("example.com".to_owned(), 443))
    );
}

#[tokio::test]
async fn shadowed_lowercase_socks_proxy_does_not_trigger_bridge_when_uppercase_overrides() {
    let mut env = vec![
        (
            "http_proxy".to_owned(),
            "socks4://127.0.0.1:1080".to_owned(),
        ),
        (
            "https_proxy".to_owned(),
            "socks5://127.0.0.1:1080".to_owned(),
        ),
        ("HTTP_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned()),
        ("HTTPS_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned()),
    ];
    rewrite_proxy_env(&mut env).await.unwrap();
    assert_eq!(
        env,
        vec![
            ("HTTP_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned()),
            ("HTTPS_PROXY".to_owned(), "http://127.0.0.1:7890".to_owned()),
        ]
    );
}
