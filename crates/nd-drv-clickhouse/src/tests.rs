use std::fmt::Write as _;

use nd_driver::{Chunk, Connection};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::*;

async fn read_request(socket: &mut TcpStream) -> (String, String) {
    let mut request = Vec::new();
    loop {
        let mut buf = [0; 4096];
        let n = socket.read(&mut buf).await.unwrap();
        assert!(n > 0, "incomplete request");
        request.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&request);
        if let Some((headers, body)) = text.split_once("\r\n\r\n") {
            let length = headers
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .unwrap()
                .1
                .trim()
                .parse::<usize>()
                .unwrap();
            if body.len() >= length {
                return (headers.to_owned(), body.to_owned());
            }
        }
    }
}

async fn compatibility(supported: &[&str]) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let supported = supported
        .iter()
        .map(|s| (*s).to_owned())
        .collect::<Vec<_>>();
    let server = tokio::spawn(async move {
        for step in 0..4 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let (headers, body) = read_request(&mut socket).await;
            let uri = headers.lines().next().unwrap();
            for (name, value) in FORMAT_SETTINGS {
                assert_eq!(
                    uri.contains(&format!("{name}={value}")),
                    step >= 2 && supported.iter().any(|s| s == name),
                    "unexpected setting in request: {uri}"
                );
            }
            let response = match step {
                0 => {
                    assert_eq!(body, "SELECT version(), currentDatabase()");
                    "[\"version()\",\"currentDatabase()\"]\n[\"String\",\"String\"]\n[\"24.1\",\"default\"]\n".to_owned()
                }
                1 => {
                    assert!(body.starts_with("SELECT name FROM system.settings WHERE name IN ("));
                    for (name, _) in FORMAT_SETTINGS {
                        assert!(body.contains(name));
                    }
                    let mut response = "[\"name\"]\n[\"String\"]\n".to_owned();
                    for name in &supported {
                        writeln!(response, "[\"{name}\"]").unwrap();
                    }
                    response
                }
                _ => {
                    assert_eq!(body, "SELECT amount");
                    // Decimal256 and UInt256 values must survive unquoted JSON too.
                    "[\"amount\",\"id\"]\n[\"Decimal(76, 20)\",\"UInt256\"]\n[12345678901234567890.12345678901234567890,1234567890123456789012345678901234567890]\n".to_owned()
                }
            };
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nX-ClickHouse-Format: {FORMAT}\r\nConnection: close\r\n\r\n{response}",
                        response.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let target = ClickhouseTarget {
        host: "127.0.0.1".into(),
        port,
        database: "default".into(),
        user: "default".into(),
        tls: TlsMode::Disable,
        ca_file: None,
        ssh: None,
        proxy: None,
        client_cert: None,
    };
    let conn = connect(&target, None, None, None).await.unwrap();
    assert_eq!(conn.server().version, "24.1");
    let expected = vec![vec![
        Some("12345678901234567890.12345678901234567890".to_owned()),
        Some("1234567890123456789012345678901234567890".to_owned()),
    ]];
    assert_eq!(conn.rows("SELECT amount", false).await.unwrap(), expected);
    let (out, mut input) = mpsc::channel(16);
    conn.execute("SELECT amount", out).await.unwrap();
    let mut rows = Vec::new();
    while let Some(chunk) = input.recv().await {
        if let Chunk::Rows(batch) = chunk {
            rows.extend(batch);
        }
    }
    assert_eq!(rows, expected);
    server.await.unwrap();
}

#[tokio::test]
async fn older_server_without_decimal_quoting() {
    compatibility(&["output_format_json_quote_64bit_integers"]).await;
}

#[tokio::test]
async fn server_without_optional_format_settings() {
    compatibility(&[]).await;
}

#[tokio::test]
async fn modern_server_keeps_supported_format_settings() {
    compatibility(
        &FORMAT_SETTINGS
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>(),
    )
    .await;
}
