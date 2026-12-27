//! One network boundary for all Chromium targets, including workers and
//! speculative connects. SOCKS5 carries the original name. Only a trusted
//! upstream with proxy DNS enabled can resolve it on Chromium's behalf.
use crate::fetch::guards::{is_ssrf_ip, private_egress_allowed, validate_url_basic};
use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
};

pub(crate) const FLAGS: &[&str] = &[
    "--proxy-bypass-list=<-loopback>",
    "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
    "--disable-quic",
    "--disable-background-networking",
    "--dns-prefetch-disable",
    "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
];

type Probes = Arc<Mutex<std::collections::HashSet<String>>>;

pub(crate) struct Boundary {
    pub server: String,
    task: JoinHandle<()>,
    probes: Probes,
    pub generation: String,
}
impl Drop for Boundary {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(crate) struct Probe<'a>(&'a Boundary, String);
impl Probe<'_> {
    pub fn url(&self) -> String {
        format!("http://{}/", self.1)
    }
    pub fn verify(&self) -> Result<(), String> {
        if self
            .0
            .probes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(&self.1)
        {
            return Err("browser did not use the guarded proxy. CDP must share Donsetch's loopback network and support isolated proxy settings".into());
        }
        Ok(())
    }
}
impl Drop for Probe<'_> {
    fn drop(&mut self) {
        self.0
            .probes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.1);
    }
}

impl Boundary {
    pub fn probe(&self) -> Probe<'_> {
        let host = format!(
            "{}.invalid",
            crate::handles::random_base62(30).to_ascii_lowercase()
        );
        self.probes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(host.clone());
        Probe(self, host)
    }

    pub async fn start() -> Result<Self, String> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|e| e.to_string())?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let probes = Probes::default();
        let pending = probes.clone();
        let task = tokio::spawn(async move {
            let mut jobs = JoinSet::new();
            loop {
                tokio::select! {
                    _ = jobs.join_next(), if !jobs.is_empty() => {},
                    conn = listener.accept(), if jobs.len() < 64 => {
                        let Ok((socket,_)) = conn else {break};
                        jobs.spawn(serve(socket, addr, pending.clone()));
                    }
                }
            }
        });
        Ok(Self {
            server: format!("socks5://{addr}"),
            task,
            probes,
            generation: crate::handles::random_base62(32),
        })
    }
}

async fn destination(sock: &mut TcpStream) -> io::Result<(String, u16)> {
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    if sock.read_u8().await? != 5 {
        return Err(bad());
    }
    let mut methods = vec![0; sock.read_u8().await? as usize];
    sock.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        return Err(bad());
    }
    sock.write_all(&[5, 0]).await?;
    let mut head = [0; 4];
    sock.read_exact(&mut head).await?;
    if head[..3] != [5, 1, 0] {
        return Err(bad());
    }
    let host = match head[3] {
        1 => Ipv4Addr::from(sock.read_u32().await?).to_string(),
        4 => format!("[{}]", Ipv6Addr::from(sock.read_u128().await?)),
        3 => {
            let mut name = vec![0; sock.read_u8().await? as usize];
            sock.read_exact(&mut name).await?;
            if name.is_empty()
                || !name
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(b))
            {
                return Err(bad());
            }
            String::from_utf8(name).map_err(|_| bad())?
        }
        _ => return Err(bad()),
    };
    Ok((host, sock.read_u16().await?))
}

fn approved(addrs: &[SocketAddr], own: SocketAddr, private: bool) -> bool {
    !addrs.is_empty()
        && addrs
            .iter()
            .all(|a| *a != own && (private || !is_ssrf_ip(&a.ip())))
}

/// The pre-navigation gate and the SOCKS boundary must agree about who
/// resolves a proxied name. A direct connection still needs local DNS checks.
pub(crate) async fn browser_url(raw: &str) -> Result<url::Url, crate::error::FetchError> {
    if crate::config::cfg().proxy.remote_dns {
        let url = validate_url_basic(raw)?;
        let route = crate::egress::request_route::RequestRoute::configured();
        if route.proxy_for(url.as_str())?.is_some() {
            return Ok(url);
        }
    }
    crate::fetch::guards::ensure_url_safe(raw).await
}

async fn open(
    socket: &mut TcpStream,
    own: SocketAddr,
    pending: Probes,
) -> io::Result<Option<TcpStream>> {
    let (host, port) = destination(socket).await?;
    if port == 80
        && pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&host)
    {
        return Ok(None);
    }
    // SOCKS carries no scheme. Never bypass a scheme-specific denial by
    // putting TLS or WebSockets on a non-standard port.
    let (scheme, other) = if port == 443 {
        ("https", "http")
    } else {
        ("http", "https")
    };
    let alt = validate_url_basic(&format!("{other}://{host}:{port}/")).map_err(io::Error::other)?;
    let url =
        validate_url_basic(&format!("{scheme}://{host}:{port}/")).map_err(io::Error::other)?;
    let host = url.host_str().ok_or(io::ErrorKind::InvalidData)?;
    let route = crate::egress::request_route::RequestRoute::configured();
    let mut upstream = route.proxy_for(url.as_str()).map_err(io::Error::other)?;
    // A SOCKS request for an alternate TLS port carries no scheme. Do not
    // fall back to a direct connection when only an HTTPS proxy was set.
    if !matches!(port, 80 | 443) && upstream.is_none() {
        upstream = route.proxy_for(alt.as_str()).map_err(io::Error::other)?;
    }
    if crate::config::cfg().proxy.remote_dns
        && let Some(proxy) = &upstream
        && let Some(name) = url.domain()
    {
        return proxy
            .connect(name, port)
            .await
            .map(Some)
            .map_err(io::Error::other);
    }
    let addrs = crate::egress::dns::resolve(host, port)
        .await
        .map_err(io::Error::other)?;
    if !approved(&addrs, own, private_egress_allowed()) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if let Some(proxy) = upstream {
        let ip = addrs.iter().find(|a| a.is_ipv4()).unwrap_or(&addrs[0]).ip();
        return proxy
            .connect(&ip.to_string(), port)
            .await
            .map(Some)
            .map_err(io::Error::other);
    }
    TcpStream::connect(addrs.as_slice()).await.map(Some)
}

async fn serve(mut socket: TcpStream, own: SocketAddr, pending: Probes) -> io::Result<()> {
    let Ok(Ok(peer)) =
        tokio::time::timeout(Duration::from_secs(12), open(&mut socket, own, pending)).await
    else {
        return socket.write_all(&[5, 2, 0, 1, 0, 0, 0, 0, 0, 0]).await;
    };
    socket.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    if let Some(mut peer) = peer {
        tokio::io::copy_bidirectional(&mut socket, &mut peer).await?;
    } else {
        let mut buf = [0; 4096];
        tokio::time::timeout(Duration::from_secs(3), socket.read(&mut buf)).await??;
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 2\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nok").await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_private_answer_rejects_the_whole_dial_list() {
        let own = "127.0.0.1:1234".parse().unwrap();
        let public = "93.184.216.34:443".parse().unwrap();
        assert!(approved(&[public], own, false));
        assert!(!approved(
            &[public, "[::1]:443".parse().unwrap()],
            own,
            false
        ));
        assert!(!approved(&[], own, true));
        assert!(!approved(&[own], own, true));
    }

    #[tokio::test]
    async fn browser_proxy_receives_the_name_only_on_a_trusted_route() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut cfg = crate::config::DonsetchConfig::default();
        cfg.proxy.from_environment = false;
        cfg.proxy.remote_dns = true;
        cfg.proxy.https = format!("http://{}", listener.local_addr().unwrap());
        cfg.proxy.no_proxy = "direct.invalid".to_string();
        crate::config::install(cfg).unwrap();
        let name = "upstream-only.invalid";
        browser_url(&format!("https://{name}:8443/")).await.unwrap();
        crate::egress::dns::remember("direct.invalid", 443, &["127.0.0.1:443".parse().unwrap()]);
        assert!(browser_url("https://direct.invalid/").await.is_err());
        assert!(browser_url("https://localhost/").await.is_err());
        let upstream = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            while !buf.ends_with(b"\r\n\r\n") {
                buf.push(stream.read_u8().await.unwrap());
            }
            assert!(buf.starts_with(b"CONNECT upstream-only.invalid:8443 HTTP/1.1\r\n"));
            stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        });
        let boundary = Boundary::start().await.unwrap();
        let mut socket = TcpStream::connect(boundary.server.trim_start_matches("socks5://"))
            .await
            .unwrap();
        socket
            .write_all(&[5, 1, 0, 5, 1, 0, 3, name.len() as u8])
            .await
            .unwrap();
        socket.write_all(name.as_bytes()).await.unwrap();
        socket.write_u16(8443).await.unwrap();
        let mut reply = [0; 12];
        tokio::time::timeout(Duration::from_secs(3), socket.read_exact(&mut reply))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&reply[..4], &[5, 0, 5, 0]);
        upstream.await.unwrap();
    }

    #[tokio::test]
    async fn changed_dns_is_checked_again_at_the_socket() {
        let ip = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = ip.local_addr().unwrap();
        let name = "rebind.donsetch.test";
        crate::egress::dns::remember(
            name,
            addr.port(),
            &[SocketAddr::new([93, 184, 216, 34].into(), addr.port())],
        );
        crate::fetch::guards::ensure_url_safe(&format!("http://{name}:{}/", addr.port()))
            .await
            .unwrap();
        crate::egress::dns::remember(name, addr.port(), &[addr]);
        let b = Boundary::start().await.unwrap();
        let mut s = TcpStream::connect(b.server.strip_prefix("socks5://").unwrap())
            .await
            .unwrap();
        s.write_all(&[5, 1, 0, 5, 1, 0, 3, name.len() as u8])
            .await
            .unwrap();
        s.write_all(name.as_bytes()).await.unwrap();
        s.write_u16(addr.port()).await.unwrap();
        let mut reply = [0; 12];
        s.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply[..4], &[5, 0, 5, 2]);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), ip.accept())
                .await
                .is_err()
        );
    }
}
