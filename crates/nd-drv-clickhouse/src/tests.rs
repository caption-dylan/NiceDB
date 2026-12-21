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

async fn compatibility(supported: &[&str], readonly: &str) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let supported = supported
        .iter()
        .map(|s| (*s).to_owned())
        .collect::<Vec<_>>();
    let readonly = readonly.to_owned();
    let server = tokio::spawn(async move {
        for step in 0..10 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let (headers, body) = read_request(&mut socket).await;
            let uri = headers.lines().next().unwrap();
            for (name, value) in FORMAT_SETTINGS {
                assert_eq!(
                    uri.contains(&format!("{name}={value}")),
                    step >= 2 && readonly != "1" && supported.iter().any(|s| s == name),
                    "unexpected setting in request: {uri}"
                );
            }
            let response = match step {
                0 => {
                    assert_eq!(body, "SELECT version(), currentDatabase()");
                    "[\"version()\",\"currentDatabase()\"]\n[\"String\",\"String\"]\n[\"24.1\",\"default\"]\n".to_owned()
                }
                1 => {
                    assert!(
                        body.starts_with("SELECT name, value FROM system.settings WHERE name IN (")
                    );
                    for (name, _) in FORMAT_SETTINGS {
                        assert!(body.contains(name));
                    }
                    assert!(body.contains("'readonly'"));
                    let mut response = format!(
                        "[\"name\",\"value\"]\n[\"String\",\"String\"]\n[\"readonly\",\"{readonly}\"]\n"
                    );
                    for name in &supported {
                        writeln!(response, "[\"{name}\",\"0\"]").unwrap();
                    }
                    response
                }
                2 | 3 => {
                    assert_eq!(body, "SELECT amount");
                    // Decimal256 and UInt256 values must survive unquoted JSON too.
                    "[\"amount\",\"id\"]\n[\"Decimal(76, 20)\",\"UInt256\"]\n[12345678901234567890.12345678901234567890,1234567890123456789012345678901234567890]\n".to_owned()
                }
                4 => {
                    assert_eq!(body, "SELECT name FROM system.databases ORDER BY name");
                    "[\"name\"]\n[\"String\"]\n[\"default\"]\n[\"analytics\"]\n".to_owned()
                }
                _ => "[\"name\"]\n[\"String\"]\n".to_owned(),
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
    let schema = conn.schema().await.unwrap();
    assert_eq!(schema.databases, ["default", "analytics"]);
    assert_eq!(schema.current_database, "default");
    server.await.unwrap();
}

#[tokio::test]
async fn older_server_without_decimal_quoting() {
    compatibility(&["output_format_json_quote_64bit_integers"], "0").await;
}

#[tokio::test]
async fn server_without_optional_format_settings() {
    compatibility(&[], "0").await;
}

#[tokio::test]
async fn modern_server_keeps_supported_format_settings() {
    compatibility(
        &FORMAT_SETTINGS
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>(),
        "0",
    )
    .await;
}

#[tokio::test]
async fn readonly_account_keeps_server_format_defaults() {
    compatibility(
        &[
            "output_format_json_quote_64bit_integers",
            "output_format_decimal_trailing_zeros",
        ],
        "1",
    )
    .await;
}

#[tokio::test]
async fn readonly_two_can_still_use_format_settings() {
    compatibility(&["output_format_decimal_trailing_zeros"], "2").await;
}

#[tokio::test]
#[ignore = "requires ND_CLICKHOUSE_HOST, ND_CLICKHOUSE_USER and ND_CLICKHOUSE_PASSWORD"]
async fn live_schema_read_only() {
    let target = ClickhouseTarget {
        host: std::env::var("ND_CLICKHOUSE_HOST").unwrap(),
        port: 8123,
        database: "default".into(),
        user: std::env::var("ND_CLICKHOUSE_USER").unwrap(),
        tls: TlsMode::Disable,
        ca_file: None,
        ssh: None,
        proxy: None,
        client_cert: None,
    };
    let password = std::env::var("ND_CLICKHOUSE_PASSWORD").unwrap();
    let conn = connect(&target, Some(&password), None, None).await.unwrap();
    let schema = conn.schema().await.unwrap();
    assert!(schema.databases.contains(&"default".to_owned()));
    assert_eq!(schema.current_database, "default");
    assert_eq!(schema.namespaces.len(), 1);
    println!(
        "version={}, databases={}, tables={}",
        conn.server().version,
        schema.databases.len(),
        schema.namespaces[0].tables.len()
    );
}
