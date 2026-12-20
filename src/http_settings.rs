//! Exercise a real client with proxy variables isolated from other tests.

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

pub async fn check(send: impl AsyncFn(String)) -> Option<String> {
    // Run this test alone in a child. Both proxies point at the origin so
    // even a misrouted request stays local and we can see its request line.
    const PORT: &str = "XLARGE_TEST_HTTP_PORT";
    if let Ok(port) = std::env::var(PORT) {
        let address = format!("127.0.0.1:{}", port.parse::<u16>().expect("loopback port"));
        send(format!("http://{address}")).await;
        send(format!("https://{address}")).await;
        return None;
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the test server");
    let address = listener.local_addr().expect("test server address");
    let proxy = format!("http://{address}");
    let mut child = tokio::process::Command::new(std::env::current_exe().expect("test executable"))
        .arg("--exact")
        .arg(std::thread::current().name().expect("test name"))
        .env(PORT, address.port().to_string())
        .env("ALL_PROXY", &proxy)
        .env("HTTPS_PROXY", &proxy)
        .env_remove("all_proxy")
        .env_remove("https_proxy")
        .env_remove("HTTP_PROXY")
        .env_remove("http_proxy")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .kill_on_drop(true)
        .spawn()
        .expect("start isolated client");

    let receive = async {
        let (socket, _) = listener.accept().await.expect("HTTP connection");
        let mut reader = BufReader::new(socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(
                reader.read_line(&mut headers).await.expect("HTTP header"),
                0
            );
        }
        let headers = headers.to_ascii_lowercase();
        let length = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .map_or(0, |length| length.parse().expect("numeric content length"));
        reader
            .read_exact(&mut vec![0; length])
            .await
            .expect("request body");
        reader
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nConnection: close\r\n\r\n?")
            .await
            .expect("send malformed success");
        drop(reader);
        let (mut socket, _) = listener.accept().await.expect("HTTPS connection");
        // A direct TLS handshake starts with 0x16. A proxy gets CONNECT.
        (
            headers,
            socket.read_u8().await.expect("first handshake byte"),
        )
    };
    let (headers, first) = tokio::select! {
        seen = receive => seen,
        status = child.wait() => panic!("client exited before both requests: {status:?}"),
    };
    assert!(child.wait().await.expect("wait for client").success());
    assert!(
        headers
            .split_whitespace()
            .nth(1)
            .expect("request target")
            .starts_with('/')
            && !headers.contains("\r\naccept-encoding:")
            && first == 0x16,
        "expected a direct request without compression and a TLS handshake (0x16), got {first:#x} and {headers}"
    );
    Some(headers)
}
