//! A small HTTP proxy on 127.0.0.1 that only connects to the public internet.
//!
//! The video cache points yt-dlp at it for links chosen by VRChat worlds.
//! yt-dlp follows redirects, embedded links and playlists by itself, so
//! checking the link beforehand can't keep it off the user's own network.
//! Here every connection is checked as it's made: the name is looked up once
//! and the connection goes to the very address that was checked.

use std::io::Write;
use std::net::{IpAddr, Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::Mutex;
use std::time::Duration;

/// The refusal, sent as the 403's reason so yt-dlp repeats it in its error.
pub const REFUSED: &str = "Videos on your own network aren't cached.";

/// The proxy's port. Starts it on first use; it then runs until Chocola exits.
pub fn port() -> std::io::Result<u16> {
    static PORT: Mutex<Option<u16>> = Mutex::new(None);
    let mut port = PORT.lock().unwrap_or_else(|e| e.into_inner());
    if port.is_none() {
        *port = Some(start(is_public)?);
    }
    Ok(port.unwrap_or_default())
}

pub(crate) fn start(allowed: fn(IpAddr) -> bool) -> std::io::Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    std::thread::Builder::new().name("chocola-public-proxy".into()).spawn(move || {
        for client in listener.incoming().flatten() {
            let _ = std::thread::Builder::new().spawn(move || {
                let _ = handle(client, allowed);
            });
        }
    })?;
    Ok(port)
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            // 100.64/10 is carrier NAT, also used by Tailscale and NetBird.
            !(v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_multicast() || v4.is_broadcast() || a == 0 || (a == 100 && b & 0xC0 == 64))
        }
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_public(IpAddr::V4(v4)),
            None => {
                let first = v6.segments()[0];
                !(v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || first & 0xFE00 == 0xFC00 || first & 0xFFC0 == 0xFE80)
            }
        },
    }
}

/// Where a proxy request wants to go.
#[derive(Debug, PartialEq)]
struct Target<'a> {
    host: &'a str,
    port: u16,
    /// Path to ask the site for; None for CONNECT, which is just a tunnel.
    path: Option<&'a str>,
}

/// Only the two proxy forms are accepted, so an ordinary request (say from a
/// web page poking at local ports) gets nothing.
fn target<'a>(method: &str, uri: &'a str) -> Option<Target<'a>> {
    let (authority, path) = if method == "CONNECT" {
        (uri, None)
    } else {
        let rest = uri.get(..7).filter(|s| s.eq_ignore_ascii_case("http://")).map(|_| &uri[7..])?;
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        (&rest[..end], Some(&rest[end..]))
    };
    // A port is digits after the last ':' that isn't inside [an IPv6 address].
    let (host, port) = match authority.rsplit_once(':').filter(|(_, p)| !p.contains(']')) {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (authority, if path.is_some() { 80 } else { 443 }),
    };
    let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    (!host.is_empty() && !host.contains(['@', '\\'])).then_some(Target { host, port, path })
}

/// Looks the name up once and connects to one of exactly the addresses that
/// were checked. Err is the status line to answer with.
fn connect(t: &Target, allowed: fn(IpAddr) -> bool) -> Result<TcpStream, String> {
    let addrs: Vec<_> = (t.host, t.port).to_socket_addrs().map_err(|_| "502 Couldn't find that site.")?.collect();
    if addrs.iter().any(|a| !allowed(a.ip())) {
        return Err(format!("403 {REFUSED}"));
    }
    addrs
        .iter()
        .find_map(|a| TcpStream::connect_timeout(a, Duration::from_secs(10)).ok())
        .ok_or_else(|| "502 Couldn't connect to that site.".to_string())
}

fn handle(mut client: TcpStream, allowed: fn(IpAddr) -> bool) -> std::io::Result<()> {
    let refuse = |c: &mut TcpStream, status: &str| write!(c, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let Some(head) = crate::video_cache::read_head(&mut client) else { return refuse(&mut client, "400 Bad Request") };
    let (first, headers) = head.split_once("\r\n").unwrap_or((&head, ""));
    let mut words = first.split(' ');
    let (method, uri) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let Some(target) = target(method, uri) else { return refuse(&mut client, "400 Bad Request") };
    let mut site = match connect(&target, allowed) {
        Ok(s) => s,
        Err(status) => return refuse(&mut client, &status),
    };
    match target.path {
        None => client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")?,
        Some(path) => {
            // One request per connection, so the next one is checked too.
            let slash = if path.starts_with('/') { "" } else { "/" };
            let mut out = format!("{method} {slash}{path} HTTP/1.1\r\nConnection: close\r\n");
            for line in headers.split("\r\n").filter(|l| !l.is_empty()) {
                let name = line.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
                if !matches!(name.as_str(), "connection" | "keep-alive" | "proxy-connection" | "proxy-authorization") {
                    out.push_str(line);
                    out.push_str("\r\n");
                }
            }
            out.push_str("\r\n");
            site.write_all(out.as_bytes())?;
        }
    }
    // Pass bytes both ways until either side is done. No timeout here: a long
    // download is silent in one direction, and yt-dlp has its own.
    client.set_read_timeout(None)?;
    let (mut from_client, mut to_site) = (client.try_clone()?, site.try_clone()?);
    std::thread::Builder::new().spawn(move || {
        let _ = std::io::copy(&mut from_client, &mut to_site);
        let _ = to_site.shutdown(Shutdown::Both);
    })?;
    let _ = std::io::copy(&mut site, &mut client);
    client.shutdown(Shutdown::Both)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn ask(port: u16, request: &str) -> String {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        c.write_all(request.as_bytes()).unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn private_addresses_are_refused() {
        let port = port().unwrap();
        for host in [
            "127.0.0.1:8123",
            "localhost",
            "0.0.0.0",
            "192.168.1.1",
            "10.0.0.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.100.100.100",
            "[::1]",
            "[fd00::1]",
            "[fe80::1]",
            "[::ffff:192.168.1.1]:80",
        ] {
            for request in [format!("GET http://{host}/x HTTP/1.1\r\n\r\n"), format!("CONNECT {host} HTTP/1.1\r\n\r\n")] {
                assert!(ask(port, &request).starts_with(&format!("HTTP/1.1 403 {REFUSED}")), "{request}");
            }
        }
        // Numeric spellings: refused, or not found where Windows won't take them.
        for host in ["2130706433", "127.1", "0x7f000001"] {
            let answer = ask(port, &format!("CONNECT {host}:80 HTTP/1.1\r\n\r\n"));
            assert!(answer.starts_with("HTTP/1.1 403") || answer.starts_with("HTTP/1.1 502 Couldn't find"), "{host}: {answer}");
        }
        for ip in ["1.1.1.1", "100.128.0.1", "2606:4700:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn only_proxy_requests_are_understood() {
        assert_eq!(target("GET", "http://a.example?q"), Some(Target { host: "a.example", port: 80, path: Some("?q") }));
        assert_eq!(target("CONNECT", "[2606::1]:8443"), Some(Target { host: "2606::1", port: 8443, path: None }));
        for (method, uri) in [("GET", "/"), ("GET", "https://a.example/"), ("GET", "http:///x"), ("GET", "http://a.example\\@127.0.0.1/"), ("CONNECT", "a:99999"), ("", "")] {
            assert_eq!(target(method, uri), None, "{method} {uri}");
        }
    }

    #[test]
    fn allowed_requests_are_passed_on() {
        let site = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let at = site.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut heads = Vec::new();
            for _ in 0..2 {
                let (mut c, _) = site.accept().unwrap();
                heads.push(crate::video_cache::read_head(&mut c).unwrap());
                c.write_all(b"HTTP/1.1 200 OK\r\n\r\nhello").unwrap();
            }
            heads
        });
        let port = start(|_| true).unwrap();
        let plain = ask(port, &format!("GET http://{at}/a?b HTTP/1.1\r\nHost: x\r\nProxy-Connection: keep-alive\r\n\r\n"));
        assert_eq!(plain, "HTTP/1.1 200 OK\r\n\r\nhello");
        let tunnel = ask(port, &format!("CONNECT {at} HTTP/1.1\r\n\r\nGET /t HTTP/1.1\r\n\r\n"));
        assert_eq!(tunnel, "HTTP/1.1 200 Connection established\r\n\r\nHTTP/1.1 200 OK\r\n\r\nhello");
        assert_eq!(server.join().unwrap(), ["GET /a?b HTTP/1.1\r\nConnection: close\r\nHost: x\r\n\r\n", "GET /t HTTP/1.1\r\n\r\n"]);
    }
}
