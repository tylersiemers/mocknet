//! The one API request the benchmark makes: creating the devices.

use std::net::SocketAddr;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("cannot reach the API: {0}")]
    Io(#[from] std::io::Error),
    #[error("the API answered: {0}")]
    Refused(String),
}

/// Creates devices of all three vendors in one request.
pub async fn create_devices(
    api: SocketAddr,
    count: u16,
    first_port: Option<u16>,
    username: &str,
    password: &str,
) -> Result<(), ApiError> {
    let first_port = first_port.map(|port| format!(r#""first_port":{port},"#));
    let first_port = first_port.unwrap_or_default();
    // `{:?}` quotes plain text the way JSON does.
    let body = format!(
        r#"{{"count":{count},{first_port}"hostname":"dev-{{n:05}}",
        "profiles":{{"cisco-ios":6,"nokia-sros":3,"mynewos":1}},
        "credentials":{{"username":{username:?},"password":{password:?}}}}}"#
    );
    let request = format!(
        "POST /api/v1/devices/bulk HTTP/1.1\r\nHost: {api}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = TcpStream::connect(api).await?;
    stream.write_all(request.as_bytes()).await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    if answer.starts_with("HTTP/1.1 201 ") {
        Ok(())
    } else {
        Err(ApiError::Refused(answer))
    }
}
