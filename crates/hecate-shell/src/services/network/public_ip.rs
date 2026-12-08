//! The public IP, from api.ipify.org (what `Network.qml` asked with curl): one plain HTTP
//! request, no TLS stack for a value the network path can see anyway.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const HOST: &str = "api.ipify.org";

pub async fn fetch() -> std::io::Result<String> {
    tokio::time::timeout(Duration::from_secs(5), request())
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out"))?
}

async fn request() -> std::io::Result<String> {
    let mut s = TcpStream::connect((HOST, 80)).await?;
    s.write_all(
        format!("GET / HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\nUser-Agent: hecate-shell\r\n\r\n")
            .as_bytes(),
    )
    .await?;
    let mut buf = Vec::new();
    s.take(4096).read_to_end(&mut buf).await?;
    parse(&String::from_utf8_lossy(&buf))
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "not an address"))
}

/// The body of a 200 reply, if it is an IP address.
pub fn parse(reply: &str) -> Option<String> {
    let (head, body) = reply.split_once("\r\n\r\n")?;
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        return None;
    }
    let ip = body.trim();
    ip.parse::<std::net::IpAddr>().ok().map(|_| ip.to_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_only_an_address() {
        assert_eq!(
            super::parse("HTTP/1.1 200 OK\r\nA: b\r\n\r\n1.2.3.4"),
            Some("1.2.3.4".into())
        );
        assert_eq!(
            super::parse("HTTP/1.1 200 OK\r\n\r\n2001:db8::1\n"),
            Some("2001:db8::1".into())
        );
        assert_eq!(super::parse("HTTP/1.1 200 OK\r\n\r\n<html>"), None);
        assert_eq!(super::parse("HTTP/1.1 503 Busy\r\n\r\n1.2.3.4"), None);
    }
}
