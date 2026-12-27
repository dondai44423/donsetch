//! Fetch guards: SSRF prevention and binary content detection.
//!
//! These run BEFORE any network or extraction step so the caller
//! gets a clean, structured error instead of raw bytes or a
//! connection to a private address.

use std::net::IpAddr;

/// True if the URL's host is a private/loopback/link-local
/// address that must never be fetched (SSRF guard).
///
/// Handles literal IPs and well-known localhost names. This
/// is a synchronous helper that only handles literal/obvious
/// names : hostname DNS safety is enforced by the async
/// `ensure_url_safe` which resolves hostnames and rejects
/// private addresses.
pub fn is_ssrf_host(host: &str) -> bool {
    // url::Url::host_str() keeps brackets on IPv6 literals :
    // strip them so the IP parser actually sees an IP.
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    // Literal IP?
    if let Ok(ip) = unbracketed.parse::<IpAddr>() {
        return is_private_ip(&ip);
    }
    // Well-known localhost names (strip trailing DNS root dot so `foo.localhost.`
    // is caught the same as `foo.localhost`).
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    h == "localhost" || h.ends_with(".localhost") || h == "0.0.0.0" || h == "[::1]" || h == "::1"
}

/// IP-level SSRF check for post-resolution validation.
/// A hostname that resolves to a private address is just as
/// dangerous as a literal one (DNS pinning closes the
/// hostname/rebinding bypass).
pub fn is_ssrf_ip(ip: &IpAddr) -> bool {
    is_private_ip(ip)
}

/// IP-level SSRF check for DNS-resolved addresses (post-resolution
/// pinning tier): same strictness as `is_ssrf_ip` EXCEPT the RFC
/// 2544 benchmarking block 198.18.0.0/15. Fake-ip TUN networks
/// (mihomo/Clash/Surge/etc.) map every hostname into that block and
/// route the actual dial through the TUN device; treating it as
/// private bricks the tool for those users while protecting nothing:
/// the block is an IETF-reserved no-service range, not a reachable
/// private network. Every real SSRF surface (RFC 1918, loopback,
/// link-local, CGNAT, ULA, documentation ranges) stays blocked at
/// the resolved tier. Literal 198.18.x in a URL stays blocked via
/// `is_ssrf_ip`: a literal has no legitimate destination.
pub fn is_ssrf_resolved_ip(ip: &IpAddr) -> bool {
    if let IpAddr::V4(v4) = ip {
        let o = v4.octets();
        if o[0] == 198 && (o[1] == 18 || o[1] == 19) {
            return false;
        }
    }
    is_private_ip(ip)
}

/// Escape hatch for deliberate private egress (CLI power users,
/// local services): DONSETCH_ALLOW_PRIVATE_EGRESS must be explicitly
/// true to disable the SSRF guard chain end to end. Default off.
pub(crate) fn private_egress_allowed() -> bool {
    crate::config::cfg().fetch.allow_private_egress
}

fn is_private_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || (v4.octets()[0] == 198 && (v4.octets()[1] == 18 || v4.octets()[1] == 19)) // 198.18.0.0/15 benchmarking
                || (v4.octets()[0] >= 240) // 240.0.0.0/4 reserved
                || (v4.octets()[0] == 0) // 0.0.0.0/8 (software)
                // Carrier-grade NAT: 100.64.0.0/10
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 0x40)
                // 192.88.99.0/24 (6to4 relay anycast) : deprecated/reserved
                || (v4.octets()[0] == 192 && v4.octets()[1] == 88 && v4.octets()[2] == 99)
        }
        IpAddr::V6(v6) => {
            // IPv4-mapped (::ffff:a.b.c.d) is the v4 address :
            // check it as v4 or it slips past every v6 rule.
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private_ip(&IpAddr::V4(v4));
            }
            // IPv4-compat ::a.b.c.d (deprecated) also maps.
            if let Some(v4) = v6.to_ipv4() {
                // to_ipv4 returns Some for ::ffff: and :: forms;
                // if we already handled mapped, this catches compat.
                // Only treat as v4 if the v6 is in ::/96 compat range.
                let segs = v6.segments();
                if segs[0] == 0 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0 && segs[4] == 0 {
                    return is_private_ip(&IpAddr::V4(v4));
                }
            }
            // Translated / tunnelled forms carry a v4 address in the
            // low bits, and the box that turns them back into v4
            // packets sits INSIDE the network: NAT64 (RFC 6052
            // well-known 64:ff9b::/96, RFC 8215 local-use
            // 64:ff9b:1::/48) is how IPv6-only hosts reach v4 at all,
            // so 64:ff9b::a9fe:a9fe is 169.254.169.254 there. 6to4
            // (2002:V4::/16) embeds it in the next 32 bits. Judge the
            // embedded address, as the mapped form above is judged.
            if let Some(v4) = embedded_ipv4(v6)
                && is_private_ip(&IpAddr::V4(v4))
            {
                return true;
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                // Link-local: fe80::/10
                || (v6.segments()[0] & 0xffc0) == 0xfe80
                // Unique local: fc00::/7
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                // Documentation: 2001:db8::/32
                || (v6.segments()[0] == 0x2001 && v6.segments()[1] == 0x0db8)
                // Benchmarking / reserved etc.: treat 0100::/64? Use generic reserved check via multicast+unspecified already.
                // Discard prefix 100::/64 is also reserved.
                || (v6.segments()[0] == 0x0100)
        }
    }
}

/// The IPv4 address a NAT64 or 6to4 IPv6 address stands for, if any.
fn embedded_ipv4(v6: &std::net::Ipv6Addr) -> Option<std::net::Ipv4Addr> {
    let s = v6.segments();
    let low = |a: u16, b: u16| std::net::Ipv4Addr::from(((a as u32) << 16) | b as u32);
    // NAT64 well-known prefix 64:ff9b::/96 and local-use 64:ff9b:1::/48.
    if s[0] == 0x0064 && s[1] == 0xff9b {
        if s[2..6] == [0, 0, 0, 0] {
            return Some(low(s[6], s[7]));
        }
        if s[2] == 0x0001 {
            return Some(low(s[6], s[7]));
        }
    }
    // 6to4: 2002:AABB:CCDD::/48 stands for AA.BB.CC.DD.
    if s[0] == 0x2002 {
        return Some(low(s[1], s[2]));
    }
    None
}

/// Display label only. Never turn a refused URL into a different request.
/// Omit the whole address when userinfo is present or cannot be ruled out.
pub(crate) fn display_fetch_url(raw: &str) -> &str {
    if raw.contains('@')
        && url::Url::parse(raw)
            .ok()
            .is_none_or(|url| !url.username().is_empty() || url.password().is_some())
    {
        "[URL omitted]"
    } else {
        raw
    }
}

/// Centralized URL safety check (synchronous part).
///
/// Validates:
/// - scheme is http or https only
/// - no credentials in URL (username/password)
/// - host present and not SSRF (literal IP ranges, localhost names)
/// - not denied by the installed local rules (`crate::rules::rules()`):
///   a winning `deny` rule returns `FetchError::Denied`
/// - does NOT do DNS resolution (use `ensure_url_safe` for that)
///
/// Returns the parsed Url on success, or a FetchError that the
/// caller should surface directly. This is the single sync gate
/// for fetch, crawl and web_screenshot.
pub fn validate_url_basic(url_str: &str) -> Result<url::Url, crate::error::FetchError> {
    validate_url_basic_with_policy(url_str, private_egress_allowed(), crate::rules::rules())
}

/// The sync guard core behind `validate_url_basic` and
/// `ensure_url_safe`, with the egress policy and the ruleset passed in.
/// Order: parse, scheme, credentials, host present, rule denial, SSRF
/// host. Only a winning `deny` rule refuses; an `allow` winner passes
/// the URL exactly as an empty ruleset would. `allow_private_egress`
/// does not lift a denial.
pub(crate) fn validate_url_basic_with_policy(
    url_str: &str,
    allow_private_egress: bool,
    rules: &crate::rules::RuleSet,
) -> Result<url::Url, crate::error::FetchError> {
    let url = url::Url::parse(url_str)
        .map_err(|_| crate::error::FetchError::InvalidUrl(url_str.into()))?;
    let scheme = url.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(crate::error::FetchError::Ssrf(format!(
            "scheme {scheme} not allowed : only http/https : blocked by design"
        )));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(crate::error::FetchError::Ssrf(
            "URL contains credentials : SSRF guard".into(),
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| crate::error::FetchError::InvalidUrl(url_str.into()))?;
    // The operator's rules run before the SSRF host check so a denied
    // host reports the rule, not a private-address block, and before
    // any DNS work in `ensure_url_safe`. Moving or changing this check
    // needs the same change in docs/rules-architecture.md.
    if let Some(denial) = rules.denial(&url) {
        return Err(denial.into_error(url.as_str()));
    }
    if is_ssrf_host(host) && !allow_private_egress {
        return Err(crate::error::FetchError::Ssrf(format!(
            "{host} is a private/loopback address : SSRF guard (set DONSETCH_ALLOW_PRIVATE_EGRESS to override)"
        )));
    }
    // Also check host_str for bracketed IPv6 that Url keeps brackets on? is_ssrf_host handles it.
    Ok(url)
}

/// Direct navigation checks the URL, rules and all local DNS answers.
/// The transport also checks the addresses at connect time. A successful
/// preflight is never permission to dial an unchecked answer later.
pub async fn ensure_url_safe(url_str: &str) -> Result<url::Url, crate::error::FetchError> {
    let allow_private_egress = private_egress_allowed();
    let url = validate_url_basic_with_policy(url_str, allow_private_egress, crate::rules::rules())?;
    // Deliberate opt-out: skip the DNS resolution tier entirely.
    if allow_private_egress {
        return Ok(url);
    }
    let host: String = url.host_str().unwrap_or("").to_owned();
    // Literal IP already blocked by validate_url_basic; only hostnames need DNS.
    // Fail closed on resolution errors for browser/network navigation.
    // The shared resolver cache (`egress::dns`) keeps repeat checks cheap on
    // a box with no local caching daemon.
    let port = url.port_or_known_default().unwrap_or(443);
    for addr in crate::egress::dns::resolve(&host, port).await? {
        if is_ssrf_resolved_ip(&addr.ip()) {
            return Err(crate::error::FetchError::Ssrf(format!(
                "{host} resolves to private/loopback address {} : SSRF guard (set DONSETCH_ALLOW_PRIVATE_EGRESS to override)",
                addr.ip()
            )));
        }
    }
    Ok(url)
}

/// Proxied names are pinned by the connector unless the upstream is
/// trusted with DNS. Both modes check literals and rules before connecting.
pub async fn ensure_url_safe_via(
    url_str: &str,
    proxy: Option<&crate::egress::proxy::Proxy>,
) -> Result<url::Url, crate::error::FetchError> {
    use crate::egress::proxy::ProxyScheme;
    match proxy.map(|proxy| proxy.scheme) {
        Some(ProxyScheme::Http | ProxyScheme::Socks5) => validate_url_basic(url_str),
        None => ensure_url_safe(url_str).await,
    }
}

/// Validate a redirect target URL string relative to a base URL.
/// Used per redirect hop. A non-http(s) scheme is
/// `FetchError::NonHttpRedirect` carrying the scheme; everything else
/// is judged by `validate_url_basic` (credentials, SSRF hosts, local
/// rules, so a hop into a denied host is `FetchError::Denied`).
pub fn validate_redirect_url(
    base: &url::Url,
    location: &str,
) -> Result<url::Url, crate::error::FetchError> {
    let next = base
        .join(location)
        .map_err(|_| crate::error::FetchError::Http(format!("bad redirect target: {location}")))?;
    if !matches!(next.scheme(), "http" | "https") {
        return Err(crate::error::FetchError::NonHttpRedirect(
            next.scheme().to_string(),
        ));
    }
    // Apply centralized validation to the joined URL so missing hosts
    // and credentials are rejected consistently with direct fetches.
    validate_url_basic(next.as_str())?;
    Ok(next)
}

/// Header values must never carry CR/LF/NUL: a value smuggled
/// from a response (e.g. a cookie) into a request line would
/// split/inject headers on the wire (request splitting).
pub fn valid_header_value(v: &str) -> bool {
    !v.contains('\r') && !v.contains('\n') && !v.contains('\0')
}

/// True if the content-type header indicates binary (non-text)
/// content that should not be passed to the extract pipeline.
pub fn is_binary_content_type(ct: &str) -> bool {
    let ct = ct.to_lowercase();
    let ct = ct.split(';').next().unwrap_or("").trim();
    // Allow text-ish types through.
    if ct.is_empty()
        || ct.starts_with("text/")
        || ct.contains("html")
        || ct.contains("xml")
        || ct.contains("json")
        || ct.contains("javascript")
        || ct.contains("pdf")
        || ct.contains("rss")
        || ct.contains("atom")
        || ct.contains("yaml")
        || ct.contains("csv")
        || ct == "application/x-www-form-urlencoded"
    {
        return false;
    }
    // Everything else under image/video/audio/application is binary.
    ct.starts_with("image/")
        || ct.starts_with("video/")
        || ct.starts_with("audio/")
        || ct.starts_with("font/")
        || ct.starts_with("application/")
            && !ct.contains("json")
            && !ct.contains("xml")
            && !ct.contains("javascript")
            && !ct.contains("pdf")
}

pub fn is_pdf(body: &[u8], content_type: &str) -> bool {
    (body.len() >= 5 && body.starts_with(b"%PDF-")) || content_type.to_lowercase().contains("pdf")
}

/// Whether the URL is PDF-shaped: its path (query stripped,
/// case-insensitive) ends in `.pdf`, has a `pdf` segment, or ends in
/// `/pdf` (arXiv, IACR, many journal endpoints). The document fetch and
/// the tool's routing both use this shape.
pub(crate) fn is_pdf_url_like(url: &str) -> bool {
    let path = url.split('?').next().unwrap_or(url).to_lowercase();
    if path.ends_with(".pdf") {
        return true;
    }
    // Path-segment "/pdf/" or trailing "/pdf".
    let no_scheme = path
        .strip_prefix("https://")
        .or_else(|| path.strip_prefix("http://"))
        .unwrap_or(&path);
    let path_part = no_scheme.split_once('/').map(|(_, p)| p).unwrap_or("");
    let segs: Vec<&str> = path_part.split('/').filter(|s| !s.is_empty()).collect();
    segs.contains(&"pdf") || path_part.ends_with("/pdf")
}

pub fn is_binary_body(body: &[u8]) -> bool {
    if body.is_empty() {
        return false;
    }
    if body.starts_with(b"%PDF-") {
        return false;
    }
    const MAGIC: &[&[u8]] = &[
        b"\x89PNG",
        b"\xff\xd8\xff",
        b"GIF8",
        b"\x1f\x8b",
        b"PK\x03\x04",
        b"\x7fELF",
        b"\x00\x00\x01\x00",
        b"\x00\x00\x02\x00",
        b"RIFF",
        b"\x00asm",
    ];
    for m in MAGIC {
        if body.starts_with(m) {
            return true;
        }
    }
    // BMP is a bare 2-byte "BM" + a 4-byte LE file size. A text/plain
    // document can also start with "BM" ("BMW..."), so require the
    // declared size field to be plausible against the body length
    // (E16); anything else falls through to the byte statistics below.
    if body.len() >= 6
        && body.starts_with(b"BM")
        && u32::from_le_bytes([body[2], body[3], body[4], body[5]]) as usize <= body.len()
    {
        return true;
    }
    let scan = &body[..body.len().min(1024)];
    let nulls = scan.iter().filter(|&&b| b == 0).count();
    nulls > 3 || (nulls > 0 && nulls as f64 / scan.len() as f64 > 0.01)
}

pub fn is_binary(body: &[u8], content_type: &str) -> bool {
    if is_pdf(body, content_type) {
        return false;
    }
    is_binary_content_type(content_type) || is_binary_body(body)
}

#[cfg(test)]
mod tests {

    #[test]
    fn bm_text_prefix_is_not_binary_but_real_bmp_is() {
        // A plain-text article starting with "BM": declared size field
        // is nonsense against the body length -> text.
        let text = b"BMW just unveiled the 2027 iX5 with 800km range";
        assert!(!is_binary_body(text), "E16: BM text false positive");
        // A real BMP: header size field = plausible file length.
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&100u32.to_le_bytes());
        bmp.extend_from_slice(&[0u8; 96]);
        assert!(is_binary_body(&bmp), "real BMP still binary");
    }
    use super::*;

    #[test]
    fn ssrf_blocks_loopback_v4() {
        assert!(is_ssrf_host("127.0.0.1"));
        assert!(is_ssrf_host("127.0.1.5"));
        assert!(is_ssrf_host("10.0.0.1"));
        assert!(is_ssrf_host("192.168.1.1"));
        assert!(is_ssrf_host("172.16.0.1"));
        assert!(is_ssrf_host("172.31.255.255"));
        assert!(is_ssrf_host("169.254.1.1"));
        assert!(is_ssrf_host("0.0.0.0"));
    }

    #[test]
    fn ssrf_blocks_loopback_v6() {
        assert!(is_ssrf_host("::1"));
        assert!(is_ssrf_host("fe80::1"));
        assert!(is_ssrf_host("fc00::1"));
        assert!(is_ssrf_host("fd12:3456::1"));
    }

    #[test]
    fn ssrf_blocks_localhost_names() {
        assert!(is_ssrf_host("localhost"));
        assert!(is_ssrf_host("localhost."));
        assert!(is_ssrf_host("myapp.localhost"));
    }

    #[test]
    fn ssrf_allows_public() {
        assert!(!is_ssrf_host("93.184.216.34"));
        assert!(!is_ssrf_host("example.com"));
        assert!(!is_ssrf_host("1.1.1.1"));
        assert!(!is_ssrf_host("8.8.8.8"));
    }

    #[test]
    fn ssrf_carrier_grade_nat() {
        assert!(is_ssrf_host("100.64.0.1"));
        assert!(!is_ssrf_host("100.128.0.1"));
    }

    #[test]
    fn ssrf_blocks_ipv4_mapped_v6() {
        assert!(is_ssrf_host("[::ffff:127.0.0.1]"));
        assert!(is_ssrf_host("[::ffff:169.254.169.254]"));
        assert!(is_ssrf_host("[::ffff:10.0.0.1]"));
        assert!(is_ssrf_host("[fd12:3456::1]"));
        assert!(is_ssrf_host("[fe80::1]"));
    }

    // End to end through the async tier: the literal now reaches
    // dns::resolve as an answer (no lookup) and is judged there too.
    #[tokio::test]
    async fn ensure_url_safe_refuses_a_nat64_literal_and_reads_a_public_v6_literal() {
        let e = ensure_url_safe("http://[64:ff9b::a9fe:a9fe]/")
            .await
            .unwrap_err();
        assert!(matches!(e, crate::error::FetchError::Ssrf(_)), "{e:?}");
        let e = ensure_url_safe("http://[::1]:8799/").await.unwrap_err();
        assert!(matches!(e, crate::error::FetchError::Ssrf(_)), "{e:?}");
        // A public v6 literal used to die here with Dns("[2606:...]").
        let u = ensure_url_safe("http://[2606:4700::1111]/").await.unwrap();
        assert_eq!(u.host_str(), Some("[2606:4700::1111]"));
    }

    // A NAT64 translator delivers 64:ff9b::<v4> to <v4> from inside
    // the network; 6to4 embeds the v4 address the same way. The
    // embedded address is judged like the mapped form, at every tier
    // (literal, resolved AAAA, connect-time filter share this
    // predicate).
    #[test]
    fn ssrf_blocks_nat64_and_6to4_embedding_a_private_v4() {
        // NAT64 well-known prefix: metadata, loopback, RFC1918.
        assert!(is_ssrf_host("[64:ff9b::a9fe:a9fe]"));
        assert!(is_ssrf_host("[64:ff9b::7f00:1]"));
        assert!(is_ssrf_host("[64:ff9b::169.254.169.254]"));
        assert!(is_ssrf_host("[64:ff9b::10.0.0.1]"));
        // RFC 8215 local-use prefix.
        assert!(is_ssrf_host("[64:ff9b:1::7f00:1]"));
        assert!(is_ssrf_host("[64:ff9b:1:abcd::a9fe:a9fe]"));
        // 6to4 with an embedded loopback / link-local.
        assert!(is_ssrf_host("[2002:7f00:1::1]"));
        assert!(is_ssrf_host("[2002:a9fe:a9fe::]"));
        // The same forms around a public v4 stay reachable.
        assert!(!is_ssrf_host("[64:ff9b::5db8:d822]")); // 93.184.216.34
        assert!(!is_ssrf_host("[64:ff9b:1::5db8:d822]"));
        assert!(!is_ssrf_host("[2002:5db8:d822::1]"));
        // Neighbouring prefixes are ordinary global addresses.
        assert!(!is_ssrf_host("[64:ff9c::7f00:1]"));
        assert!(!is_ssrf_host("[2003:7f00:1::1]"));
        let ip: IpAddr = "64:ff9b::a9fe:a9fe".parse().unwrap();
        assert!(
            is_ssrf_resolved_ip(&ip),
            "a resolved AAAA is judged the same way"
        );
    }

    #[test]
    fn ssrf_ip_level_check() {
        use std::net::IpAddr;
        let ip: IpAddr = "::ffff:127.0.0.1".parse().unwrap();
        assert!(is_ssrf_ip(&ip));
        let ip: IpAddr = "::ffff:8.8.8.8".parse().unwrap();
        assert!(!is_ssrf_ip(&ip));
    }

    #[test]
    fn header_value_validation() {
        assert!(valid_header_value("plain value; charset=utf-8"));
        assert!(!valid_header_value("a\r\nX-Evil: 1"));
        assert!(!valid_header_value("a\nb"));
        assert!(!valid_header_value("a\0b"));
    }

    #[test]
    fn binary_content_type_detection() {
        assert!(is_binary_content_type("image/png"));
        assert!(is_binary_content_type("image/jpeg"));
        assert!(is_binary_content_type("video/mp4"));
        assert!(is_binary_content_type("audio/mpeg"));
        assert!(is_binary_content_type("application/octet-stream"));
        assert!(is_binary_content_type("application/zip"));
        assert!(is_binary_content_type("font/woff2"));
    }

    #[test]
    fn text_content_type_allowed() {
        assert!(!is_binary_content_type("text/html"));
        assert!(!is_binary_content_type("text/plain"));
        assert!(!is_binary_content_type("text/html; charset=utf-8"));
        assert!(!is_binary_content_type("application/json"));
        assert!(!is_binary_content_type("application/xml"));
        assert!(!is_binary_content_type("application/pdf"));
        assert!(!is_binary_content_type("application/javascript"));
        assert!(!is_binary_content_type("text/csv"));
        assert!(!is_binary_content_type("application/rss+xml"));
        assert!(!is_binary_content_type(""));
    }

    #[test]
    fn binary_body_null_bytes() {
        assert!(is_binary_body(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a]));
        assert!(is_binary_body(b"hello\x00world\x00\x00\x00"));
        assert!(!is_binary_body(b"hello world"));
        assert!(!is_binary_body(b""));
        assert!(!is_binary_body(b"<html>no nulls here</html>"));
    }

    #[test]
    fn is_binary_combines_both() {
        assert!(is_binary(b"\x00\x00\x00", "text/html"));
        assert!(is_binary(b"fake png", "image/png"));
        assert!(!is_binary(b"hello", "text/plain"));
        assert!(!is_binary(b"<html>", "text/html; charset=utf-8"));
    }

    #[test]
    fn pdf_not_binary_by_magic() {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        pdf.extend_from_slice(&[0x00; 200]);
        pdf.extend_from_slice(b"\n%%EOF\n");
        assert!(
            !is_binary_body(&pdf),
            "PDF body must not be flagged as binary"
        );
        assert!(!is_binary(&pdf, "application/pdf"));
        assert!(is_pdf(&pdf, "application/pdf"));
    }

    #[test]
    fn pdf_not_binary_by_content_type() {
        let body = b"\x00\x00\x00\x00\x00\x00\x00\x00";
        assert!(!is_binary(body, "application/pdf"));
    }

    #[test]
    fn pdf_detected_by_magic_bytes() {
        assert!(is_pdf(b"%PDF-1.7", ""));
        assert!(is_pdf(b"%PDF-1.4", "application/octet-stream"));
        assert!(is_pdf(b"not a pdf", "application/pdf"));
        assert!(!is_pdf(b"<html>", "text/html"));
    }

    // New centralized URL validation tests (task 2 regressions)
    #[test]
    fn validate_url_rejects_credentials() {
        assert!(validate_url_basic("https://user:pass@example.com/").is_err());
        assert!(validate_url_basic("https://user@example.com/").is_err());
        assert!(validate_url_basic("https://example.com/").is_ok());
    }

    #[test]
    fn validate_url_rejects_non_http() {
        assert!(validate_url_basic("file:///etc/passwd").is_err());
        assert!(validate_url_basic("ftp://example.com/file").is_err());
        assert!(validate_url_basic("javascript:alert(1)").is_err());
        assert!(validate_url_basic("data:text/html,hi").is_err());
        assert!(validate_url_basic("http://example.com/").is_ok());
        assert!(validate_url_basic("https://example.com/").is_ok());
    }

    #[test]
    fn validate_url_blocks_localhost() {
        assert!(validate_url_basic("http://localhost/").is_err());
        assert!(validate_url_basic("http://127.0.0.1/").is_err());
        assert!(validate_url_basic("http://[::1]/").is_err());
        assert!(validate_url_basic("http://10.0.0.1/").is_err());
        assert!(validate_url_basic("http://192.168.1.1/").is_err());
    }

    #[test]
    fn validate_url_blocks_ipv4_mapped() {
        assert!(validate_url_basic("http://[::ffff:127.0.0.1]/").is_err());
        assert!(validate_url_basic("http://[::ffff:10.0.0.1]/").is_err());
    }

    #[test]
    fn validate_url_blocks_multicast_and_reserved() {
        assert!(is_ssrf_host("224.0.0.1"));
        assert!(is_ssrf_host("239.255.255.250"));
        assert!(is_ssrf_host("ff02::1"));
        assert!(is_ssrf_host("192.0.2.1"));
        assert!(is_ssrf_host("198.51.100.1"));
        assert!(is_ssrf_host("203.0.113.1"));
        assert!(validate_url_basic("http://224.0.0.1/").is_err());
        assert!(validate_url_basic("http://192.0.2.1/").is_err());
    }

    #[test]
    fn validate_url_allows_public() {
        assert!(validate_url_basic("https://example.com/").is_ok());
        assert!(validate_url_basic("https://93.184.216.34/").is_ok());
        assert!(validate_url_basic("https://8.8.8.8/path?q=1").is_ok());
    }

    #[test]
    fn validate_redirect_blocks_ssrf() {
        let base = url::Url::parse("https://example.com/").unwrap();
        assert!(validate_redirect_url(&base, "http://127.0.0.1/evil").is_err());
        assert!(validate_redirect_url(&base, "http://10.0.0.1/").is_err());
        assert!(matches!(
            validate_redirect_url(&base, "file:///etc/passwd"),
            Err(crate::error::FetchError::NonHttpRedirect(ref s)) if s == "file"
        ));
        assert!(validate_redirect_url(&base, "https://example.com/other").is_ok());
        assert!(validate_redirect_url(&base, "/relative").is_ok());
    }

    // The non-web scheme has its own variant so the redirect loop can
    // tell it apart without reading text; an SSRF hop keeps `Ssrf`.
    #[test]
    fn a_non_http_redirect_is_its_own_variant() {
        let base = url::Url::parse("https://example.com/").unwrap();
        assert!(matches!(
            validate_redirect_url(&base, "mailto:someone@example.com"),
            Err(crate::error::FetchError::NonHttpRedirect(ref s)) if s == "mailto"
        ));
        assert!(matches!(
            validate_redirect_url(&base, "http://127.0.0.1/evil"),
            Err(crate::error::FetchError::Ssrf(_))
        ));
    }

    fn compiled_rules(section: serde_json::Value) -> crate::rules::RuleSet {
        let section: crate::rules::RulesSection = serde_json::from_value(section).unwrap();
        crate::rules::RuleSet::compile(&section).unwrap()
    }

    fn banned_deny() -> crate::rules::RuleSet {
        compiled_rules(serde_json::json!({
            "url": {
                "banned.example": {
                    "action": "deny",
                    "reason": "ip_ban",
                    "message": "use BladeBrowser for this site, or ask the human operator to download the file",
                },
            },
        }))
    }

    // Pure: the ruleset is compiled locally and passed in, so this runs
    // on any runner without installing a config.
    #[test]
    fn a_denied_host_is_refused_with_the_rule_payload() {
        let rules = banned_deny();
        for target in [
            "https://banned.example/",
            "https://www.banned.example/publication/123_Example",
            "http://www.banned.example:8443/x?y=1",
        ] {
            let e = validate_url_basic_with_policy(target, false, &rules).unwrap_err();
            let crate::error::FetchError::Denied {
                rule,
                message,
                kind,
                reason,
                url,
            } = &e
            else {
                panic!("{target}: expected Denied, got {e:?}");
            };
            assert_eq!(rule, "banned.example");
            assert!(message.starts_with("use BladeBrowser"), "{message}");
            assert_eq!(*kind, "walled");
            assert_eq!(reason.as_deref(), Some("ip_ban"));
            assert_eq!(url, target);
        }
        // The private-egress opt-out lifts the SSRF guard, not a rule.
        assert!(matches!(
            validate_url_basic_with_policy("https://www.banned.example/", true, &rules),
            Err(crate::error::FetchError::Denied { .. })
        ));
    }

    #[test]
    fn an_allowed_host_passes_a_ruleset_unchanged() {
        let rules = banned_deny();
        let u = validate_url_basic_with_policy("https://example.com/a?b=1", false, &rules).unwrap();
        assert_eq!(u.as_str(), "https://example.com/a?b=1");
        // A lookalike host is not a subdomain of the rule's host.
        assert!(
            validate_url_basic_with_policy("https://notbanned.example/", false, &rules).is_ok()
        );
        // An allow winner passes exactly as no rule would.
        let carve_out = compiled_rules(serde_json::json!({
            "url": {
                "banned.example": { "action": "deny", "message": "go elsewhere" },
                ".banned.example": { "action": "allow" },
            },
        }));
        assert!(
            validate_url_basic_with_policy("https://banned.example/", false, &carve_out).is_ok()
        );
        assert!(matches!(
            validate_url_basic_with_policy("https://www.banned.example/", false, &carve_out),
            Err(crate::error::FetchError::Denied { .. })
        ));
        // The empty set changes nothing.
        let empty = crate::rules::RuleSet::empty();
        assert!(
            validate_url_basic_with_policy("https://www.banned.example/", false, &empty).is_ok()
        );
    }

    // The scheme and credential checks run before the rules, and the
    // SSRF host check still applies to hosts no rule names.
    #[test]
    fn the_rule_check_sits_between_the_url_checks_and_the_ssrf_check() {
        let rules = banned_deny();
        assert!(matches!(
            validate_url_basic_with_policy("ftp://banned.example/", false, &rules),
            Err(crate::error::FetchError::Ssrf(_))
        ));
        assert!(matches!(
            validate_url_basic_with_policy("https://user:pw@banned.example/", false, &rules),
            Err(crate::error::FetchError::Ssrf(_))
        ));
        assert!(matches!(
            validate_url_basic_with_policy("http://127.0.0.1/", false, &rules),
            Err(crate::error::FetchError::Ssrf(_))
        ));
    }

    #[tokio::test]
    async fn ensure_url_safe_blocks_literal() {
        assert!(ensure_url_safe("http://127.0.0.1/").await.is_err());
        assert!(ensure_url_safe("http://[::1]/").await.is_err());
        // Public literal IPs require no DNS and must pass.
        assert!(ensure_url_safe("https://93.184.216.34/").await.is_ok());
        assert!(ensure_url_safe("https://8.8.8.8/").await.is_ok());
    }

    #[tokio::test]
    async fn ensure_url_safe_rejects_credentials() {
        assert!(
            ensure_url_safe("https://user:pass@example.com/")
                .await
                .is_err()
        );
    }

    // Needs a resolver that answers NXDOMAIN: a network that drops the query instead
    // (this box's does) turns the lookup into a timeout, which is a different error
    // class, so the end-to-end proof is a live check. The classification itself is
    // pinned offline in `mcp::server::errors::tests::a_dns_name_failure_is_permanent`.
    #[tokio::test]
    #[ignore = "network: needs a resolver that answers NXDOMAIN"]
    async fn ensure_url_safe_fail_closed_on_dns_error() {
        // Non-existent hostname must fail closed, not silently allow.
        // This proves we do not swallow DNS errors for web_screenshot.
        let res = ensure_url_safe("https://this-host-does-not-exist-12345.invalid/").await;
        assert!(res.is_err(), "non-resolvable host must fail closed, got Ok");
        let err = res.unwrap_err();
        // #248: fail closed, but as a NAME failure. This used to be an
        // `Http` string ending in "fail-closed SSRF guard", which the tool
        // classifier mapped back to `guard.ssrf`: an agent read a typo as
        // a target forbidden by policy.
        assert!(
            matches!(err, crate::error::FetchError::Dns(_)),
            "a host that does not resolve is a DNS failure, got {err:?}"
        );
        assert!(
            !format!("{err}").to_lowercase().contains("ssrf"),
            "a resolution failure must not read as a policy block: {err}"
        );
    }

    // ---- fake-ip / RFC 2544 tiering (issue #83) ----

    #[test]
    fn rfc2544_resolved_tier_allows_fake_ip_block() {
        // Fake-ip TUN networks (mihomo/Clash/Surge) resolve every
        // hostname into 198.18.0.0/15. The resolved tier must pass
        // those; the literal tier must keep blocking them.
        for addr in [
            "198.18.0.0",
            "198.18.0.25",
            "198.18.255.255",
            "198.19.0.1",
            "198.19.255.254",
        ]
        .iter()
        .map(|a| a.parse::<IpAddr>().unwrap())
        {
            assert!(
                !is_ssrf_resolved_ip(&addr),
                "resolved tier must allow fake-ip fabric address {addr}"
            );
            assert!(is_ssrf_ip(&addr), "literal tier must still block {addr}");
        }
    }

    #[test]
    fn resolved_tier_still_blocks_real_private_ranges() {
        for addr in [
            "10.0.0.1",
            "192.168.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "240.0.0.1",
            "192.0.2.1",
            "198.51.100.1",
            "203.0.113.1",
            "192.88.99.1",
            "::1",
            "fe80::1",
            "fc00::1",
            "fd12:3456::1",
            "2001:db8::1",
        ]
        .iter()
        .map(|a| a.parse::<IpAddr>().unwrap())
        {
            assert!(
                is_ssrf_resolved_ip(&addr),
                "resolved tier must keep blocking {addr}"
            );
        }
    }

    #[test]
    fn private_egress_policy_controls_literal_guard() {
        for target in [
            "http://127.0.0.1/",
            "http://198.18.0.25/",
            "http://[::ffff:169.254.169.254]/",
        ] {
            let rules = crate::rules::RuleSet::empty();
            assert!(validate_url_basic_with_policy(target, true, &rules).is_ok());
            assert!(validate_url_basic_with_policy(target, false, &rules).is_err());
        }
    }
}

// ── Reads through a proxy ──────────────────────────────────────────────
//
// These install the process config, which can happen once per process, some
// give a name an answer in the process-wide resolver cache, and the fetch-pool
// tests keep lane health in the process's test cache root: they depend on
// nextest's one process per test.
#[cfg(test)]
mod proxied_read_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

    use crate::egress::proxy::Proxy;
    use crate::error::FetchError;
    use crate::fetch::client::Fetcher;
    use crate::profile::BrowserProfile;
    use crate::search::egress::EgressPool;

    type Log = Arc<Mutex<Vec<String>>>;

    /// A name no resolver answers: a read of it that returns a page was not
    /// resolved on this machine.
    const NAME: &str = "no-such-host-for-donsetch.invalid";

    /// A name the resolver cache answers with a loopback address.
    const PRIVATE_NAME: &str = "private-answer.donsetch.test";

    /// A name the resolver cache answers with a public address.
    const PUBLIC_NAME: &str = "93.184.216.34";

    fn install(allow_private_egress: bool) {
        let mut config = crate::config::DonsetchConfig::default();
        config.proxy.from_environment = false;
        config.fetch.allow_private_egress = allow_private_egress;
        crate::config::install(config).unwrap();
        crate::egress::dns::remember(PRIVATE_NAME, 80, &["127.0.0.1:80".parse().unwrap()]);
    }

    /// Names the guard's resolver (`egress::dns::resolve`) has been asked for,
    /// answered from its cache or not.
    fn lookups() -> u64 {
        let (hits, misses) = crate::egress::dns::stats();
        hits + misses
    }

    async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> Option<String> {
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            if bytes.len() > 16384 {
                return None;
            }
            bytes.push(stream.read_u8().await.ok()?);
        }
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn page_reply() -> Vec<u8> {
        let page = format!(
            "<!doctype html><html><head><title>Through the proxy</title></head><body><article><h1>Through the proxy</h1><p>{}</p></article></body></html>",
            "The request reached the page it asked for, and this paragraph is that page's content. ".repeat(4)
        );
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        )
        .into_bytes()
    }

    /// An HTTP proxy on 127.0.0.1 that logs each request line and answers
    /// every request itself.
    async fn http_proxy() -> (u16, Log, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log: Log = Arc::default();
        let seen = Arc::clone(&log);
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let seen = Arc::clone(&seen);
                tokio::spawn(async move {
                    let head = read_head(&mut stream).await?;
                    let line = head.lines().next().unwrap_or_default().to_string();
                    seen.lock().unwrap().push(line);
                    stream.write_all(&page_reply()).await.ok()?;
                    stream.shutdown().await.ok()
                });
            }
        });
        (port, log, task)
    }

    /// A SOCKS5 proxy on 127.0.0.1 that grants every CONNECT without
    /// authentication, logs the destination it is asked for ("name
    /// host:port" or "address ip:port") and answers the tunnelled request
    /// itself.
    async fn socks5_proxy() -> (u16, Log, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log: Log = Arc::default();
        let seen = Arc::clone(&log);
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let seen = Arc::clone(&seen);
                tokio::spawn(async move {
                    let mut greeting = [0u8; 2];
                    stream.read_exact(&mut greeting).await.ok()?;
                    let mut methods = vec![0u8; usize::from(greeting[1])];
                    stream.read_exact(&mut methods).await.ok()?;
                    stream.write_all(&[0x05, 0x00]).await.ok()?;
                    let mut request = [0u8; 4];
                    stream.read_exact(&mut request).await.ok()?;
                    let destination = match request[3] {
                        0x03 => {
                            let mut name = vec![0u8; usize::from(stream.read_u8().await.ok()?)];
                            stream.read_exact(&mut name).await.ok()?;
                            format!("name {}", String::from_utf8_lossy(&name))
                        }
                        0x01 => {
                            let mut ip = [0u8; 4];
                            stream.read_exact(&mut ip).await.ok()?;
                            format!("address {}", std::net::Ipv4Addr::from(ip))
                        }
                        _ => {
                            let mut ip = [0u8; 16];
                            stream.read_exact(&mut ip).await.ok()?;
                            format!("address [{}]", std::net::Ipv6Addr::from(ip))
                        }
                    };
                    let port = stream.read_u16().await.ok()?;
                    seen.lock().unwrap().push(format!("{destination}:{port}"));
                    stream
                        .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 80])
                        .await
                        .ok()?;
                    read_head(&mut stream).await?;
                    stream.write_all(&page_reply()).await.ok()?;
                    stream.shutdown().await.ok()
                });
            }
        });
        (port, log, task)
    }

    /// A document read and a one-shot read of `url` through `proxy` (or
    /// direct): each one's status, or its error.
    async fn both_paths(proxy: Option<&Proxy>, url: &str) -> [Result<u16, FetchError>; 2] {
        let fetcher = Fetcher::new(BrowserProfile::host_default()).unwrap();
        let document = fetcher.fetch_via(url, proxy).await;
        let once = fetcher.fetch_once_via(url, &[], proxy, false, None).await;
        [document, once].map(|result| result.map(|out| out.status))
    }

    #[tokio::test]
    async fn proxy_dns_only_delegates_names_on_the_selected_proxy() {
        let mut config = crate::config::DonsetchConfig::default();
        config.proxy.from_environment = false;
        config.proxy.remote_dns = true;
        crate::config::install(config).unwrap();
        let (socks_port, socks, socks_task) = socks5_proxy().await;
        let (http_port, http, http_task) = http_proxy().await;
        let before = lookups();
        for address in [
            format!("socks5://127.0.0.1:{socks_port}"),
            format!("http://127.0.0.1:{http_port}"),
        ] {
            let proxy = Proxy::parse(&address).unwrap();
            let named = both_paths(Some(&proxy), &format!("http://{NAME}/page")).await;
            assert!(named.iter().all(|r| matches!(r, Ok(200))), "{named:?}");
            let literal = both_paths(Some(&proxy), "http://10.0.0.1/").await;
            assert!(
                literal
                    .iter()
                    .all(|r| matches!(r, Err(FetchError::Ssrf(_)))),
                "{literal:?}"
            );
        }
        assert_eq!(before, lookups());
        assert_eq!(*socks.lock().unwrap(), vec![format!("name {NAME}:80"); 2]);
        assert_eq!(
            *http.lock().unwrap(),
            vec![format!("GET http://{NAME}/page HTTP/1.1"); 2]
        );
        crate::egress::dns::remember(PRIVATE_NAME, 80, &["127.0.0.1:80".parse().unwrap()]);
        let direct = both_paths(None, &format!("http://{PRIVATE_NAME}/")).await;
        assert!(
            direct.iter().all(|r| matches!(r, Err(FetchError::Ssrf(_)))),
            "{direct:?}"
        );
        socks_task.abort();
        http_task.abort();
    }

    #[tokio::test]
    async fn proxy_cookie_proof_uses_the_configured_route() {
        let (port, http, task) = http_proxy().await;
        let mut config = crate::config::DonsetchConfig::default();
        config.proxy.from_environment = false;
        config.proxy.remote_dns = true;
        config.proxy.http = format!("http://127.0.0.1:{port}");
        crate::config::install(config).unwrap();
        let layer = crate::fetch::layer::LayerFetcher::new(false);
        let timeout = std::time::Duration::from_secs(3);
        let proof = layer
            .prove_cookies(
                &format!("http://{NAME}/proof"),
                NAME,
                "chrome-local",
                &[],
                timeout,
            )
            .await;
        assert_eq!(proof.status, 200);
        let blocked = layer
            .prove_cookies(
                "http://localhost/",
                "localhost",
                "chrome-local",
                &[],
                timeout,
            )
            .await;
        assert_eq!(blocked.status, 0);
        assert_eq!(
            *http.lock().unwrap(),
            [format!("GET http://{NAME}/proof HTTP/1.1")]
        );
        task.abort();
    }

    #[tokio::test]
    async fn a_named_local_proxy_can_relay_a_pinned_public_ip() {
        install(false);
        let (port, socks, task) = socks5_proxy().await;
        let proxy = Proxy::parse(&format!("socks5://localhost:{port}")).unwrap();
        let results = both_paths(Some(&proxy), &format!("http://{PUBLIC_NAME}/page")).await;
        assert!(results.iter().all(|r| matches!(r, Ok(200))), "{results:?}");
        assert_eq!(
            *socks.lock().unwrap(),
            vec![format!("address {PUBLIC_NAME}:80"); 2]
        );
        task.abort();
    }

    /// An unresolvable name must not reach a proxy which would answer it.
    #[tokio::test]
    async fn a_proxy_cannot_choose_its_own_destination() {
        install(false);
        let (socks_port, socks, socks_task) = socks5_proxy().await;
        let (http_port, http, http_task) = http_proxy().await;
        for (address, log) in [
            (format!("socks5://127.0.0.1:{socks_port}"), socks),
            (format!("http://127.0.0.1:{http_port}"), http),
        ] {
            let proxy = Proxy::parse(&address).unwrap();
            let results = both_paths(Some(&proxy), &format!("http://{NAME}/page")).await;
            assert!(results.iter().all(Result::is_err), "{results:?}");
            assert!(log.lock().unwrap().is_empty());
        }
        socks_task.abort();
        http_task.abort();
    }

    /// Negative: with private egress not allowed, a read with no proxy still
    /// looks the name up and refuses a private answer, and a read through a
    /// proxy is still refused a private literal or a localhost name before
    /// anything is sent.
    #[tokio::test]
    async fn the_guard_still_judges_a_direct_name_and_a_private_literal_through_a_proxy() {
        install(false);
        let before = lookups();
        let results = both_paths(None, &format!("http://{PRIVATE_NAME}/page")).await;
        let asked = lookups() - before;
        let refusal = format!("{PRIVATE_NAME} resolves to private/loopback address 127.0.0.1");
        assert!(
            results
                .iter()
                .all(|result| matches!(result, Err(FetchError::Ssrf(m)) if m.contains(&refusal)))
                && asked == 2,
            "direct: {results:?}; the guard looked the name up {asked} time(s)"
        );
        let (port, socks, task) = socks5_proxy().await;
        let proxy = Proxy::parse(&format!("socks5://127.0.0.1:{port}")).unwrap();
        for url in [
            "http://10.0.0.1/page".to_string(),
            format!("http://127.0.0.1:{port}/page"),
            "http://[::1]/page".to_string(),
            "http://localhost/page".to_string(),
        ] {
            let results = both_paths(Some(&proxy), &url).await;
            assert!(
                results
                    .iter()
                    .all(|result| matches!(result, Err(FetchError::Ssrf(_)))),
                "{url}: {results:?}"
            );
        }
        task.abort();
        assert!(socks.lock().unwrap().is_empty(), "{:?}", socks.lock());
    }

    /// Negative: with private egress allowed, as before, the guard looks no
    /// name up, direct or through a proxy, and lets a private literal
    /// through to the proxy.
    #[tokio::test]
    async fn with_private_egress_allowed_the_guard_looks_no_name_up_as_before() {
        install(true);
        let before = lookups();
        let direct = super::ensure_url_safe(&format!("http://{PRIVATE_NAME}/page")).await;
        let (port, socks, task) = socks5_proxy().await;
        let proxy = Proxy::parse(&format!("socks5://127.0.0.1:{port}")).unwrap();
        let named = both_paths(Some(&proxy), &format!("http://{NAME}/page")).await;
        let literal = both_paths(Some(&proxy), "http://10.0.0.1/page").await;
        let asked = lookups() - before;
        task.abort();
        let seen = socks.lock().unwrap().clone();
        assert!(
            direct.is_ok()
                && named
                    .iter()
                    .chain(&literal)
                    .all(|result| matches!(result, Ok(200)))
                && asked == 0
                && seen.contains(&format!("name {NAME}:80"))
                && seen.iter().any(|line| line.ends_with(" 10.0.0.1:80")),
            "direct: {direct:?}; through the proxy: {named:?} {literal:?}; the guard looked a name up {asked} time(s); the proxy saw {seen:?}"
        );
    }

    /// The process config for fetch-pool reads: `proxy.fetch_rotate` on,
    /// private egress not allowed.
    fn install_rotation() {
        let mut config = crate::config::DonsetchConfig::default();
        config.proxy.from_environment = false;
        config.proxy.fetch_rotate = true;
        config.fetch.allow_private_egress = false;
        crate::config::install(config).unwrap();
    }

    /// How a fixture proxy refuses every request.
    #[derive(Clone, Copy, Debug)]
    enum Refusal {
        /// SOCKS5: the no-auth greeting is accepted and every CONNECT gets
        /// this reply code.
        Socks5(u8),
        /// HTTP: every request gets this status line.
        Http(&'static str),
        /// HTTP: every request is read and the connection closed unanswered.
        HttpHangUp,
    }

    /// A proxy on 127.0.0.1 that refuses every request as `refusal` says and
    /// counts the connections it accepts.
    async fn refusing_proxy(
        refusal: Refusal,
    ) -> (Proxy, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&accepted);
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    match refusal {
                        Refusal::Socks5(reply) => {
                            let mut greeting = [0u8; 2];
                            stream.read_exact(&mut greeting).await.ok()?;
                            let mut methods = vec![0u8; usize::from(greeting[1])];
                            stream.read_exact(&mut methods).await.ok()?;
                            stream.write_all(&[0x05, 0x00]).await.ok()?;
                            let mut request = [0u8; 4];
                            stream.read_exact(&mut request).await.ok()?;
                            let address = match request[3] {
                                0x03 => usize::from(stream.read_u8().await.ok()?),
                                0x01 => 4,
                                _ => 16,
                            };
                            let mut rest = vec![0u8; address + 2];
                            stream.read_exact(&mut rest).await.ok()?;
                            stream
                                .write_all(&[0x05, reply, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                                .await
                                .ok()?;
                        }
                        Refusal::Http(status) => {
                            read_head(&mut stream).await?;
                            let reply = format!(
                                "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            );
                            stream.write_all(reply.as_bytes()).await.ok()?;
                        }
                        Refusal::HttpHangUp => {
                            read_head(&mut stream).await?;
                        }
                    }
                    stream.shutdown().await.ok()
                });
            }
        });
        let scheme = match refusal {
            Refusal::Socks5(_) => "socks5",
            Refusal::Http(_) | Refusal::HttpHangUp => "http",
        };
        let proxy = Proxy::parse(&format!("{scheme}://127.0.0.1:{port}")).unwrap();
        (proxy, accepted, task)
    }

    /// A fetch pool of one lane through `proxy`, and a fetcher drawing on it.
    fn pool_of(proxy: &Proxy) -> (Arc<EgressPool>, Fetcher) {
        let pool = Arc::new(EgressPool::new(vec![proxy.clone()]));
        let fetcher = Fetcher::new(BrowserProfile::host_default())
            .unwrap()
            .with_egress(Arc::clone(&pool));
        (pool, fetcher)
    }

    /// The error a one-shot read of `url` through `proxy` fails with.
    async fn one_shot_error(proxy: &Proxy, url: &str) -> FetchError {
        let fetcher = Fetcher::new(BrowserProfile::host_default()).unwrap();
        match fetcher
            .fetch_once_via(url, &[], Some(proxy), false, None)
            .await
        {
            Ok(out) => panic!("{}: {url} returned {}", proxy.wire_url(), out.status),
            Err(error) => error,
        }
    }

    fn marked(error: &FetchError) -> bool {
        matches!(error, FetchError::Io(error) if crate::fetch::layer::proxy_refused_the_target(error))
    }

    /// With fetch rotation on and private egress not allowed, a pool lane
    /// whose proxy answers that it cannot reach the target (a SOCKS5 reply
    /// 0x03 to 0x06, a CONNECT status other than 200 and 407) is not benched:
    /// public destinations still use the proxy after a target refuses a connection.
    #[tokio::test]
    async fn a_target_the_proxy_cannot_reach_does_not_bench_its_lane() {
        install_rotation();
        let before = lookups();
        for refusal in [Refusal::Socks5(0x04), Refusal::Http("502 Bad Gateway")] {
            let (proxy, accepted, task) = refusing_proxy(refusal).await;
            let (pool, fetcher) = pool_of(&proxy);
            let mut reads = Vec::new();
            for n in 1..=2 {
                let url = format!("https://93.184.216.{n}/");
                let connections = accepted.load(Ordering::SeqCst);
                let result = fetcher.fetch_persona(&url).await.map(|out| out.status);
                reads.push((result, accepted.load(Ordering::SeqCst) - connections));
            }
            task.abort();
            let id = proxy.id();
            let picked = pool.pick_fetch("example.org", true).map(|lane| lane.id);
            assert!(
                reads
                    .iter()
                    .all(|(result, connections)| *connections > 0
                        && result.as_ref().is_err_and(marked))
                    && !pool.is_dead(&id)
                    && picked.as_deref() == Some(id.as_str()),
                "{refusal:?}: (result, proxy connections) per read {reads:?}; benched: {}; the pool picks {picked:?}",
                pool.is_dead(&id)
            );
        }
        // Each refusal as the transport reports it, noted on a lane as the
        // fetch path notes a failed read.
        for refusal in [
            Refusal::Socks5(0x03),
            Refusal::Socks5(0x04),
            Refusal::Socks5(0x05),
            Refusal::Socks5(0x06),
            Refusal::Http("502 Bad Gateway"),
            Refusal::Http("503 Service Unavailable"),
        ] {
            let (proxy, _, task) = refusing_proxy(refusal).await;
            let error = one_shot_error(&proxy, "https://93.184.216.33/").await;
            task.abort();
            let id = proxy.id();
            let pool = EgressPool::new(vec![proxy]);
            for _ in 0..3 {
                crate::fetch::client::note_lane_outcome(&pool, "93.184.216.33", &id, &error);
            }
            let picked = pool.pick_fetch("example.org", true).map(|lane| lane.id);
            assert!(
                marked(&error) && !pool.is_dead(&id) && picked.as_deref() == Some(id.as_str()),
                "{refusal:?}: {error:?}; benched: {}; the pool picks {picked:?}",
                pool.is_dead(&id)
            );
        }
        let asked = lookups() - before;
        assert_eq!(
            asked, 0,
            "the guard looked a target name up {asked} time(s)"
        );
    }

    /// Negative: a pool lane that cannot be used is still benched and the
    /// pool leaves it for the direct egress: a proxy port that refuses the
    /// connection, a SOCKS5 proxy that answers with a general server failure
    /// (0x01) and an HTTP proxy that closes the connection unanswered.
    #[tokio::test]
    async fn a_lane_that_cannot_be_used_is_still_benched() {
        install_rotation();
        // A public literal isolates the proxy refusal from DNS failures.
        let url = format!("https://{PUBLIC_NAME}/");
        let refused = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            Proxy::parse(&format!("socks5://127.0.0.1:{port}")).unwrap()
        };
        let (pool, fetcher) = pool_of(&refused);
        let result = fetcher.fetch_persona(&url).await.map(|out| out.status);
        let picked = pool.pick_fetch("example.org", true).map(|lane| lane.id);
        assert!(
            result.as_ref().is_err_and(|error| !marked(error))
                && pool.is_dead(&refused.id())
                && picked.as_deref() == Some("direct"),
            "{}: {result:?}; the pool picks {picked:?}",
            refused.wire_url()
        );
        for refusal in [Refusal::Socks5(0x01), Refusal::HttpHangUp] {
            let (proxy, _, task) = refusing_proxy(refusal).await;
            let error = one_shot_error(&proxy, &url).await;
            task.abort();
            let id = proxy.id();
            let pool = EgressPool::new(vec![proxy]);
            crate::fetch::client::note_lane_outcome(&pool, PUBLIC_NAME, &id, &error);
            let picked = pool.pick_fetch("example.org", true).map(|lane| lane.id);
            assert!(
                matches!(error, FetchError::Io(_))
                    && !marked(&error)
                    && pool.is_dead(&id)
                    && picked.as_deref() == Some("direct"),
                "{refusal:?}: {error:?}; the pool picks {picked:?}"
            );
        }
    }
}
