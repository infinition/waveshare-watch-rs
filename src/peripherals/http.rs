// Minimal HTTP GET/POST client using embassy-net TCP + DNS resolution.

use embassy_net::dns::DnsQueryType;
use embassy_net::tcp::TcpSocket;
use embassy_net::{IpAddress, Ipv4Address, Stack};
use embassy_time::Duration;

async fn write_all(socket: &mut TcpSocket<'_>, buf: &[u8]) -> Result<(), ()> {
    let mut written = 0;
    while written < buf.len() {
        match socket.write(&buf[written..]).await {
            Ok(0) => return Err(()),
            Ok(n) => written += n,
            Err(_) => return Err(()),
        }
    }
    Ok(())
}

pub struct HttpResponse {
    pub status: u16,
    pub body: [u8; 128],
    pub body_len: usize,
}

async fn resolve_host(stack: Stack<'_>, host: &str) -> Result<Ipv4Address, ()> {
    if let Ok(ip) = parse_ip(host) {
        return Ok(ip);
    }
    let addrs = stack
        .dns_query(host, DnsQueryType::A)
        .await
        .map_err(|_| ())?;
    for addr in addrs {
        let IpAddress::Ipv4(v4) = addr;
        return Ok(v4);
    }
    Err(())
}

/// Send an HTTP GET request and return status + truncated body.
pub async fn http_get<'a>(stack: Stack<'a>, url: &str) -> Result<HttpResponse, ()> {
    let (host, port, path) = parse_url(url)?;
    let ip = resolve_host(stack, host).await?;

    let mut rx_buf = [0u8; 1024];
    let mut tx_buf = [0u8; 512];
    let mut socket = TcpSocket::new(stack, &mut rx_buf, &mut tx_buf);
    socket.set_timeout(Some(Duration::from_secs(5)));

    socket.connect((ip, port)).await.map_err(|_| ())?;

    let mut req_buf = [0u8; 256];
    let req_len = format_request(&mut req_buf, "GET", host, path);
    write_all(&mut socket, &req_buf[..req_len]).await?;

    let mut resp_buf = [0u8; 512];
    let mut total = 0;
    loop {
        match socket.read(&mut resp_buf[total..]).await {
            Ok(0) => break,
            Ok(n) => {
                total += n;
                if total >= resp_buf.len() {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    parse_response(&resp_buf[..total])
}

/// Send an HTTP POST request and return status + truncated body.
pub async fn http_post<'a>(stack: Stack<'a>, url: &str, body: &str) -> Result<HttpResponse, ()> {
    let (host, port, path) = parse_url(url)?;
    let ip = resolve_host(stack, host).await?;

    let mut rx_buf = [0u8; 1024];
    let mut tx_buf = [0u8; 512];
    let mut socket = TcpSocket::new(stack, &mut rx_buf, &mut tx_buf);
    socket.set_timeout(Some(Duration::from_secs(5)));

    socket.connect((ip, port)).await.map_err(|_| ())?;

    let mut req_buf = [0u8; 384];
    let req_len = format_post_request(&mut req_buf, host, path, body);
    write_all(&mut socket, &req_buf[..req_len]).await?;

    let mut resp_buf = [0u8; 512];
    let mut total = 0;
    loop {
        match socket.read(&mut resp_buf[total..]).await {
            Ok(0) => break,
            Ok(n) => {
                total += n;
                if total >= resp_buf.len() {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    parse_response(&resp_buf[..total])
}

fn parse_url(url: &str) -> Result<(&str, u16, &str), ()> {
    let url = url.strip_prefix("http://").unwrap_or(url);
    let (host_port, path) = match url.find('/') {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, "/"),
    };
    let (host, port) = match host_port.find(':') {
        Some(i) => (
            &host_port[..i],
            host_port[i + 1..].parse::<u16>().unwrap_or(80),
        ),
        None => (host_port, 80),
    };
    Ok((host, port, path))
}

fn parse_ip(host: &str) -> Result<Ipv4Address, ()> {
    let mut parts = [0u8; 4];
    let mut idx = 0;
    for segment in host.split('.') {
        if idx >= 4 {
            return Err(());
        }
        parts[idx] = segment.parse::<u8>().map_err(|_| ())?;
        idx += 1;
    }
    if idx != 4 {
        return Err(());
    }
    Ok(Ipv4Address::new(parts[0], parts[1], parts[2], parts[3]))
}

fn format_request(buf: &mut [u8], method: &str, host: &str, path: &str) -> usize {
    let mut pos = 0;
    for &b in method.as_bytes() {
        if pos < buf.len() { buf[pos] = b; pos += 1; }
    }
    if pos < buf.len() { buf[pos] = b' '; pos += 1; }
    for &b in path.as_bytes() {
        if pos < buf.len() { buf[pos] = b; pos += 1; }
    }
    for &b in b" HTTP/1.1\r\nHost: " {
        if pos < buf.len() { buf[pos] = b; pos += 1; }
    }
    for &b in host.as_bytes() {
        if pos < buf.len() { buf[pos] = b; pos += 1; }
    }
    for &b in b"\r\nConnection: close\r\n\r\n" {
        if pos < buf.len() { buf[pos] = b; pos += 1; }
    }
    pos
}

fn format_post_request(buf: &mut [u8], host: &str, path: &str, body: &str) -> usize {
    let mut pos = 0;
    for &b in b"POST " {
        if pos < buf.len() { buf[pos] = b; pos += 1; }
    }
    for &b in path.as_bytes() {
        if pos < buf.len() { buf[pos] = b; pos += 1; }
    }
    for &b in b" HTTP/1.1\r\nHost: " {
        if pos < buf.len() { buf[pos] = b; pos += 1; }
    }
    for &b in host.as_bytes() {
        if pos < buf.len() { buf[pos] = b; pos += 1; }
    }
    for &b in b"\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: " {
        if pos < buf.len() { buf[pos] = b; pos += 1; }
    }
    let len = body.len();
    if len >= 100 && pos < buf.len() { buf[pos] = b'0' + (len / 100) as u8; pos += 1; }
    if len >= 10 && pos < buf.len() { buf[pos] = b'0' + ((len / 10) % 10) as u8; pos += 1; }
    if pos < buf.len() { buf[pos] = b'0' + (len % 10) as u8; pos += 1; }
    for &b in b"\r\n\r\n" {
        if pos < buf.len() { buf[pos] = b; pos += 1; }
    }
    for &b in body.as_bytes() {
        if pos < buf.len() { buf[pos] = b; pos += 1; }
    }
    pos
}

fn parse_response(data: &[u8]) -> Result<HttpResponse, ()> {
    if data.len() < 12 {
        return Err(());
    }
    let status_str = core::str::from_utf8(&data[9..12]).map_err(|_| ())?;
    let status = status_str.parse::<u16>().unwrap_or(0);

    let mut body_start = data.len();
    for i in 0..data.len().saturating_sub(3) {
        if &data[i..i + 4] == b"\r\n\r\n" {
            body_start = i + 4;
            break;
        }
    }

    let mut resp = HttpResponse {
        status,
        body: [0u8; 128],
        body_len: 0,
    };
    let body_data = &data[body_start..];
    let copy_len = body_data.len().min(128);
    resp.body[..copy_len].copy_from_slice(&body_data[..copy_len]);
    resp.body_len = copy_len;
    Ok(resp)
}
