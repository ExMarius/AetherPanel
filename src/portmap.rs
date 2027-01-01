//! Automatic router port mapping: PCP (RFC 6887), then NAT-PMP (RFC 6886),
//! then UPnP-IGD. This replicates a manual port forward: the panel asks the
//! home router to forward a TCP port to the Minecraft server, learns the
//! public address it was given, and offers that endpoint to joining players
//! (over the encrypted signaling channel, never in the public announcement).
//!
//! A mapped port is destination-independent, so a player behind any NAT —
//! even a symmetric one that defeats ICE hole punching — reaches the host
//! directly, like a classic port-forwarded server. Mappings only exist on
//! the first router hop: behind carrier-grade NAT they fail and the join
//! simply uses the other legs (WebRTC/e4mc/relay stream). Every failure is
//! quiet; mapping must never hold up or break a join.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::net::UdpSocket;

/// A public endpoint the router forwards to this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MappedEndpoint {
    pub host: String,
    pub port: u16,
}

const PCP_PORT: u16 = 5351;
const PCP_LIFETIME_SECS: u32 = 3600;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

/// Tries to map `internal_port` (TCP) on the default gateway and returns the
/// public endpoint, however the router assigned it. Protocols are tried in
/// order PCP, NAT-PMP, UPnP; the first success wins.
pub async fn map_tcp_port(internal_port: u16) -> Option<MappedEndpoint> {
    let local_ip = local_ipv4()?;
    let gateway = default_gateway(local_ip);
    if let Some(endpoint) = pcp_map_tcp(gateway, local_ip, internal_port).await {
        tracing::info!(
            "[portmap] PCP mapped {gateway}:{p} -> {local_ip}:{internal_port}",
            p = endpoint.port
        );
        return Some(endpoint);
    }
    if let Some(endpoint) = natpmp_map_tcp(gateway, local_ip, internal_port).await {
        tracing::info!(
            "[portmap] NAT-PMP mapped {gateway}:{p} -> {local_ip}:{internal_port}",
            p = endpoint.port
        );
        return Some(endpoint);
    }
    if let Some(endpoint) = upnp_map_tcp(local_ip, internal_port).await {
        tracing::info!(
            "[portmap] UPnP mapped port {} -> {local_ip}:{internal_port}",
            endpoint.port
        );
        return Some(endpoint);
    }
    tracing::debug!("[portmap] no router port mapping available for {local_ip}:{internal_port}");
    None
}

/// This host's LAN IPv4 address on the route toward the internet.
fn local_ipv4() -> Option<Ipv4Addr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    // UDP connect sends nothing; it only fixes the outgoing interface.
    socket.connect("8.8.8.8:80").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        _ => None,
    }
}

/// The default gateway: routing table where available, with LAN `.1` as a
/// last-resort guess (correct for most home routers).
fn default_gateway(local_ip: Ipv4Addr) -> Ipv4Addr {
    #[cfg(target_os = "linux")]
    if let Some(gateway) = linux_default_gateway() {
        return gateway;
    }
    #[cfg(target_os = "windows")]
    if let Some(gateway) = windows_default_gateway() {
        return gateway;
    }
    let mut octets = local_ip.octets();
    octets[3] = 1;
    Ipv4Addr::from(octets)
}

#[cfg(target_os = "linux")]
fn linux_default_gateway() -> Option<Ipv4Addr> {
    let routes = std::fs::read_to_string("/proc/net/route").ok()?;
    for line in routes.lines().skip(1) {
        let mut fields = line.split_whitespace();
        let _iface = fields.next()?;
        let destination = fields.next()?;
        let gateway = fields.next()?;
        let _flags = fields.next()?;
        if destination == "00000000" && gateway != "00000000" {
            let value = u32::from_str_radix(gateway, 16).ok()?;
            // /proc shows the address as a little-endian hex integer.
            return Some(Ipv4Addr::from(value.to_le_bytes()));
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn windows_default_gateway() -> Option<Ipv4Addr> {
    let output = std::process::Command::new("ipconfig")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        if line.contains("Default Gateway") {
            for token in line.split_whitespace() {
                let token = token.trim_matches(':');
                if let Ok(ip) = token.parse::<Ipv4Addr>() {
                    return Some(ip);
                }
            }
        }
    }
    None
}

fn random_nonce() -> [u8; 12] {
    let mut nonce = [0u8; 12];
    // No CSPRNG needed: the nonce only matches a reply to our own request.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15);
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mixed = nanos ^ counter.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    nonce[..8].copy_from_slice(&mixed.to_be_bytes());
    nonce[8..].copy_from_slice(&(mixed >> 32).to_be_bytes()[..4]);
    nonce
}

async fn gateway_exchange(
    gateway: Ipv4Addr,
    local_ip: Ipv4Addr,
    request: &[u8],
) -> Option<Vec<u8>> {
    let socket = UdpSocket::bind((local_ip, 0)).await.ok()?;
    socket.send_to(request, (gateway, PCP_PORT)).await.ok()?;
    let mut buffer = [0u8; 2048];
    let (size, from) = tokio::time::timeout(REQUEST_TIMEOUT, socket.recv_from(&mut buffer))
        .await
        .ok()?
        .ok()?;
    // Answers only count from the gateway we asked (RFC 6886 §3.2 / RFC 6887 §8).
    if from != SocketAddr::new(IpAddr::V4(gateway), PCP_PORT) {
        return None;
    }
    Some(buffer[..size].to_vec())
}

// ---------------------------------------------------------------------------
// PCP (RFC 6887): MAP opcode for TCP.
// ---------------------------------------------------------------------------

async fn pcp_map_tcp(gateway: Ipv4Addr, local_ip: Ipv4Addr, internal_port: u16) -> Option<MappedEndpoint> {
    let nonce = random_nonce();
    let request = build_pcp_map_request(local_ip, internal_port, &nonce);
    let response = gateway_exchange(gateway, local_ip, &request).await?;
    parse_pcp_map_response(&response, &nonce, internal_port)
}

/// PCP MAP request: common header (version, R|opcode=MAP, reserved,
/// lifetime, client address as IPv4-mapped IPv6) + nonce, protocol TCP,
/// internal port, suggested external port (= internal), suggested
/// external address all-zeros ("any"). 59 bytes.
fn build_pcp_map_request(local_ip: Ipv4Addr, internal_port: u16, nonce: &[u8; 12]) -> Vec<u8> {
    let mut request = Vec::with_capacity(59);
    request.push(2); // PCP version 2
    request.push(0x01); // R=0, Opcode=1 (MAP)
    request.push(0); // reserved
    request.extend_from_slice(&PCP_LIFETIME_SECS.to_be_bytes());
    request.extend_from_slice(&ipv4_mapped(local_ip));
    request.extend_from_slice(nonce);
    request.push(6); // TCP
    request.extend_from_slice(&[0, 0, 0]); // reserved
    request.extend_from_slice(&internal_port.to_be_bytes());
    request.extend_from_slice(&internal_port.to_be_bytes()); // suggested external port
    request.extend_from_slice(&[0u8; 16]); // suggested external address: any
    debug_assert_eq!(request.len(), 59);
    request
}

/// PCP MAP response: common header (version, R|opcode, result, reserved,
/// lifetime, epoch, 96 reserved bits = 24 bytes) + nonce, protocol,
/// internal port, assigned external port, assigned external address.
fn parse_pcp_map_response(bytes: &[u8], nonce: &[u8; 12], internal_port: u16) -> Option<MappedEndpoint> {
    if bytes.len() < 60 || bytes[0] != 2 || bytes[1] & 0x7f != 1 || bytes[2] != 0 {
        return None;
    }
    if &bytes[24..36] != nonce.as_slice() {
        return None;
    }
    if bytes[36] != 6 {
        return None;
    }
    let mapped_internal = u16::from_be_bytes([bytes[40], bytes[41]]);
    if mapped_internal != internal_port {
        return None;
    }
    let external_port = u16::from_be_bytes([bytes[42], bytes[43]]);
    let external_ip = ipv4_from_mapped(&bytes[44..60])?;
    if external_port == 0 {
        return None;
    }
    Some(MappedEndpoint {
        host: external_ip.to_string(),
        port: external_port,
    })
}

fn ipv4_mapped(ip: Ipv4Addr) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[10] = 0xff;
    out[11] = 0xff;
    out[12..16].copy_from_slice(&ip.octets());
    out
}

fn ipv4_from_mapped(bytes: &[u8]) -> Option<Ipv4Addr> {
    if bytes.len() != 16 {
        return None;
    }
    if bytes[..10].iter().all(|&b| b == 0) && bytes[10] == 0xff && bytes[11] == 0xff {
        Some(Ipv4Addr::new(bytes[12], bytes[13], bytes[14], bytes[15]))
    } else {
        // A genuine IPv6 external address: IPv4 guests cannot use it.
        None
    }
}

// ---------------------------------------------------------------------------
// NAT-PMP (RFC 6886).
// ---------------------------------------------------------------------------

async fn natpmp_map_tcp(gateway: Ipv4Addr, local_ip: Ipv4Addr, internal_port: u16) -> Option<MappedEndpoint> {
    let external_ip = natpmp_external_ip(gateway, local_ip).await?;
    let mut request = [0u8; 12];
    request[1] = 1; // opcode 1: map TCP
    request[4..6].copy_from_slice(&internal_port.to_be_bytes());
    request[6..8].copy_from_slice(&internal_port.to_be_bytes()); // suggested external port
    request[8..12].copy_from_slice(&PCP_LIFETIME_SECS.to_be_bytes());
    let response = gateway_exchange(gateway, local_ip, &request).await?;
    parse_natpmp_map_response(&response, internal_port).map(|port| MappedEndpoint {
        host: external_ip.to_string(),
        port,
    })
}

async fn natpmp_external_ip(gateway: Ipv4Addr, local_ip: Ipv4Addr) -> Option<Ipv4Addr> {
    // The external-address request is just version+opcode (RFC 6886 §3.2).
    let response = gateway_exchange(gateway, local_ip, &[0, 0]).await?;
    parse_natpmp_external_ip_response(&response)
}

fn parse_natpmp_external_ip_response(bytes: &[u8]) -> Option<Ipv4Addr> {
    if bytes.len() < 12 || bytes[0] != 0 || bytes[1] != 128 {
        return None;
    }
    if u16::from_be_bytes([bytes[2], bytes[3]]) != 0 {
        return None;
    }
    Some(Ipv4Addr::new(bytes[8], bytes[9], bytes[10], bytes[11]))
}

fn parse_natpmp_map_response(bytes: &[u8], internal_port: u16) -> Option<u16> {
    if bytes.len() < 16 || bytes[0] != 0 || bytes[1] != 129 {
        return None;
    }
    if u16::from_be_bytes([bytes[2], bytes[3]]) != 0 {
        return None;
    }
    if u16::from_be_bytes([bytes[8], bytes[9]]) != internal_port {
        return None;
    }
    let assigned = u16::from_be_bytes([bytes[10], bytes[11]]);
    (assigned != 0).then_some(assigned)
}

// ---------------------------------------------------------------------------
// UPnP-IGD: SSDP discovery, device description, SOAP AddPortMapping.
// ---------------------------------------------------------------------------

struct UpnpDevice {
    /// IP of the device that answered SSDP; the control URL must live there.
    host_ip: Ipv4Addr,
    description_url: String,
}

async fn upnp_map_tcp(local_ip: Ipv4Addr, internal_port: u16) -> Option<MappedEndpoint> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .no_proxy()
        .build()
        .ok()?;
    let device = upnp_discover().await?;
    let description = client
        .get(&device.description_url)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let xml = read_capped(description, 256 * 1024).await?;
    let (service_type, control_url) = upnp_find_service(&xml, &device)?;
    // First try to keep the familiar external port; routers that refuse it
    // get a second attempt with external port 0 ("router, choose for me").
    for external_port in [internal_port, 0] {
        if upnp_add_mapping(&client, &control_url, &service_type, local_ip, internal_port, external_port).await {
            let external_ip = upnp_external_ip(&client, &control_url, &service_type).await?;
            return Some(MappedEndpoint {
                host: external_ip.to_string(),
                port: if external_port != 0 { external_port } else { internal_port },
            });
        }
    }
    None
}

async fn read_capped(mut response: reqwest::Response, max: usize) -> Option<String> {
    // chunk() works without reqwest's "stream" feature.
    let mut body: Vec<u8> = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > max {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    String::from_utf8(body).ok()
}

async fn upnp_discover() -> Option<UpnpDevice> {
    let socket = UdpSocket::bind("0.0.0.0:0").await.ok()?;
    for search_target in [
        "urn:schemas-upnp-org:device:InternetGatewayDevice:2",
        "urn:schemas-upnp-org:device:InternetGatewayDevice:1",
    ] {
        let request = format!(
            "M-SEARCH * HTTP/1.1\r\nHost: 239.255.255.250:1900\r\nMan: \"ssdp:discover\"\r\nMx: 2\r\nSt: {search_target}\r\n\r\n"
        );
        if socket
            .send_to(request.as_bytes(), ("239.255.255.250", 1900u16))
            .await
            .is_err()
        {
            continue;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_millis(2500);
        let mut buffer = [0u8; 4096];
        loop {
            let remaining = deadline.checked_duration_since(tokio::time::Instant::now());
            let Some(remaining) = remaining else { break };
            match tokio::time::timeout(remaining, socket.recv_from(&mut buffer)).await {
                Ok(Ok((size, from))) => {
                    let text = String::from_utf8_lossy(&buffer[..size]);
                    if let Some(location) = header_value(&text, "location") {
                        if let IpAddr::V4(ip) = from.ip() {
                            return Some(UpnpDevice {
                                host_ip: ip,
                                description_url: location.trim().to_string(),
                            });
                        }
                    }
                }
                _ => break,
            }
        }
    }
    None
}

fn header_value(headers: &str, name: &str) -> Option<String> {
    for line in headers.lines() {
        if let Some((key, value)) = line.split_once(':') {
            if key.trim().eq_ignore_ascii_case(name) {
                return Some(value.trim().to_string());
            }
        }
    }
    None
}

/// Finds (serviceType, absolute controlURL) for the WAN IP/PPP connection
/// service. The control URL is accepted only on the SSDP responder itself,
/// over plain HTTP to its literal LAN address: a hostile device description
/// must not be able to aim our SOAP calls at other hosts.
fn upnp_find_service(xml: &str, device: &UpnpDevice) -> Option<(String, String)> {
    for service_type in [
        "urn:schemas-upnp-org:service:WANIPConnection:2",
        "urn:schemas-upnp-org:service:WANIPConnection:1",
        "urn:schemas-upnp-org:service:WANPPPConnection:1",
    ] {
        let Some(at) = xml.find(service_type) else {
            continue;
        };
        let window = &xml[at..];
        let Some(url_at) = window.find("<controlURL>") else {
            continue;
        };
        let rest = &window[url_at + "<controlURL>".len()..];
        let Some(end) = rest.find('<') else {
            continue;
        };
        let raw_url = rest[..end].trim();
        let base = device.description_url.trim_end_matches('/');
        let absolute = if let Some(stripped) = raw_url.strip_prefix("http://") {
            let _ = stripped;
            raw_url.to_string()
        } else if let Some(path) = raw_url.strip_prefix('/') {
            format!("http://{}{}", url_authority(base)?, {
                let mut s = String::from("/");
                s.push_str(path);
                s
            })
        } else {
            format!("{base}/{raw_url}")
        };
        if url_host_is(&absolute, device.host_ip) {
            return Some((service_type.to_string(), absolute));
        }
    }
    None
}

fn url_authority(url: &str) -> Option<&str> {
    let after_scheme = url.split("://").nth(1)?;
    after_scheme.split('/').next()
}

fn url_host_is(url: &str, expected: Ipv4Addr) -> bool {
    let Some(authority) = url_authority(url) else {
        return false;
    };
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.split(':').next().unwrap_or(host).trim_matches(|c| c == '[' || c == ']');
    host.parse::<Ipv4Addr>().is_ok_and(|ip| ip == expected)
}

fn soap_envelope(service_type: &str, action: &str, args: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
         <s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
         <s:Body><u:{action} xmlns:u=\"{service_type}\">{args}</u:{action}></s:Body></s:Envelope>"
    )
}

async fn upnp_soap(
    client: &reqwest::Client,
    control_url: &str,
    service_type: &str,
    action: &str,
    args: &str,
) -> Option<String> {
    let response = client
        .post(control_url)
        .header("Content-Type", "text/xml; charset=\"utf-8\"")
        .header(
            "SOAPAction",
            format!("\"{service_type}#{action}\""),
        )
        .body(soap_envelope(service_type, action, args))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    read_capped(response, 64 * 1024).await
}

fn xml_value(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let at = xml.find(&open)? + open.len();
    let rest = &xml[at..];
    let end = rest.find('<')?;
    Some(rest[..end].trim().to_string())
}

async fn upnp_add_mapping(
    client: &reqwest::Client,
    control_url: &str,
    service_type: &str,
    local_ip: Ipv4Addr,
    internal_port: u16,
    external_port: u16,
) -> bool {
    let args = format!(
        "<NewRemoteHost></NewRemoteHost>\
         <NewExternalPort>{external_port}</NewExternalPort>\
         <NewProtocol>TCP</NewProtocol>\
         <NewInternalPort>{internal_port}</NewInternalPort>\
         <NewInternalClient>{local_ip}</NewInternalClient>\
         <NewEnabled>1</NewEnabled>\
         <NewPortMappingDescription>AetherPanel</NewPortMappingDescription>\
         <NewLeaseDuration>0</NewLeaseDuration>"
    );
    upnp_soap(client, control_url, service_type, "AddPortMapping", &args)
        .await
        .is_some()
}

async fn upnp_external_ip(
    client: &reqwest::Client,
    control_url: &str,
    service_type: &str,
) -> Option<Ipv4Addr> {
    let xml = upnp_soap(client, control_url, service_type, "GetExternalIPAddress", "").await?;
    xml_value(&xml, "NewExternalIPAddress")?.parse().ok()
}

// ---------------------------------------------------------------------------
// Public IPv6 discovery. IPv6 has no NAT: on ISPs that pair IPv4 CGNAT
// with a routed IPv6 prefix this address is directly dialable from
// anywhere, which bypasses the carrier NAT entirely.
// ---------------------------------------------------------------------------

/// This host's public IPv6 address, learned from a STUN binding response
/// over IPv6 (the reflexive address is the address peers will see).
pub async fn host_ipv6() -> Option<std::net::Ipv6Addr> {
    for server in ["stun.l.google.com:19302", "stun.cloudflare.com:3478"] {
        let Ok(addrs) = tokio::net::lookup_host(server).await else {
            continue;
        };
        for addr in addrs.filter(|a| a.is_ipv6()) {
            if let Some(ip) = stun_ipv6_reflexive(addr).await {
                tracing::info!("[portmap] public IPv6 via STUN: {ip}");
                return Some(ip);
            }
        }
    }
    None
}

async fn stun_ipv6_reflexive(server: SocketAddr) -> Option<std::net::Ipv6Addr> {
    let socket = UdpSocket::bind("[::]:0").await.ok()?;
    socket.connect(server).await.ok()?;
    let nonce = random_nonce();
    let mut request = Vec::with_capacity(20);
    request.extend_from_slice(&0x0001u16.to_be_bytes()); // Binding Request
    request.extend_from_slice(&0u16.to_be_bytes()); // no attributes
    request.extend_from_slice(&0x2112_a442u32.to_be_bytes()); // magic cookie
    request.extend_from_slice(&nonce);
    socket.send(&request).await.ok()?;
    let mut buffer = [0u8; 2048];
    let (size, _) = tokio::time::timeout(Duration::from_secs(2), socket.recv_from(&mut buffer))
        .await
        .ok()?
        .ok()?;
    parse_stun_ipv6_reflexive(&buffer[..size], &nonce)
}

fn parse_stun_ipv6_reflexive(bytes: &[u8], txid: &[u8]) -> Option<std::net::Ipv6Addr> {
    if bytes.len() < 20 || bytes[0] != 0x01 || bytes[1] != 0x01 {
        return None;
    }
    if &bytes[4..8] != &0x2112_a442u32.to_be_bytes() || &bytes[8..20] != txid {
        return None;
    }
    let total = usize::from(u16::from_be_bytes([bytes[2], bytes[3]])) + 20;
    let limit = total.min(bytes.len());
    let mut offset = 20;
    while offset + 4 <= limit {
        let attr_type = u16::from_be_bytes([bytes[offset], bytes[offset + 1]]);
        let attr_len = usize::from(u16::from_be_bytes([bytes[offset + 2], bytes[offset + 3]]));
        let value_start = offset + 4;
        let value_end = value_start + attr_len;
        if value_end > limit {
            return None;
        }
        if attr_type == 0x0020 && attr_len == 20 && bytes[value_start + 1] == 2 {
            // XOR-MAPPED-ADDRESS (IPv6): address XOR (cookie || txid).
            let mut mask = [0u8; 16];
            mask[..4].copy_from_slice(&bytes[4..8]);
            mask[4..].copy_from_slice(&bytes[8..20]);
            let mut raw = [0u8; 16];
            for i in 0..16 {
                raw[i] = bytes[value_start + 4 + i] ^ mask[i];
            }
            let ip = std::net::Ipv6Addr::from(raw);
            if is_global_ipv6(ip) {
                return Some(ip);
            }
            return None;
        }
        offset = value_end + (4 - attr_len % 4) % 4;
    }
    None
}

fn is_global_ipv6(ip: std::net::Ipv6Addr) -> bool {
    if ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() {
        return false;
    }
    let first = ip.segments()[0];
    if first & 0xffc0 == 0xfe80 {
        return false; // link-local
    }
    if first & 0xfe00 == 0xfc00 {
        return false; // unique-local
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcp_request_layout() {
        let nonce = [7u8; 12];
        let request = build_pcp_map_request(Ipv4Addr::new(192, 168, 1, 50), 25565, &nonce);
        assert_eq!(request.len(), 59);
        assert_eq!(request[0], 2);
        assert_eq!(request[1], 0x01);
        assert_eq!(u32::from_be_bytes(request[3..7].try_into().unwrap()), 3600);
        assert_eq!(ipv4_from_mapped(&request[7..23]), Some(Ipv4Addr::new(192, 168, 1, 50)));
        assert_eq!(&request[23..35], &nonce);
        assert_eq!(request[35], 6);
        assert_eq!(u16::from_be_bytes([request[39], request[40]]), 25565);
        assert_eq!(u16::from_be_bytes([request[41], request[42]]), 25565);
    }

    #[test]
    fn pcp_response_round_trip() {
        let nonce = [9u8; 12];
        let mut response = vec![0u8; 60];
        response[0] = 2;
        response[1] = 0x81;
        response[2] = 0; // SUCCESS
        response[24..36].copy_from_slice(&nonce);
        response[36] = 6;
        response[40..42].copy_from_slice(&25565u16.to_be_bytes());
        response[42..44].copy_from_slice(&25566u16.to_be_bytes());
        response[44..60].copy_from_slice(&ipv4_mapped(Ipv4Addr::new(203, 0, 113, 7)));
        let endpoint = parse_pcp_map_response(&response, &nonce, 25565).unwrap();
        assert_eq!(endpoint.host, "203.0.113.7");
        assert_eq!(endpoint.port, 25566);
        // Wrong nonce, wrong port, error result: all rejected.
        assert!(parse_pcp_map_response(&response, &[0u8; 12], 25565).is_none());
        assert!(parse_pcp_map_response(&response, &nonce, 25566).is_none());
        response[2] = 7;
        assert!(parse_pcp_map_response(&response, &nonce, 25565).is_none());
    }

    #[test]
    fn natpmp_responses_parse() {
        let mut ip_response = vec![0u8; 12];
        ip_response[1] = 128;
        ip_response[8..12].copy_from_slice(&[198, 51, 100, 23]);
        assert_eq!(
            parse_natpmp_external_ip_response(&ip_response),
            Some(Ipv4Addr::new(198, 51, 100, 23))
        );
        ip_response[2] = 0;
        ip_response[3] = 9; // error code
        assert!(parse_natpmp_external_ip_response(&ip_response).is_none());

        let mut map_response = vec![0u8; 16];
        map_response[1] = 129;
        map_response[8..10].copy_from_slice(&25565u16.to_be_bytes());
        map_response[10..12].copy_from_slice(&25565u16.to_be_bytes());
        assert_eq!(parse_natpmp_map_response(&map_response, 25565), Some(25565));
        assert!(parse_natpmp_map_response(&map_response, 25566).is_none());
    }

    #[test]
    fn upnp_service_extraction_checks_origin() {
        let device = UpnpDevice {
            host_ip: Ipv4Addr::new(192, 168, 1, 1),
            description_url: "http://192.168.1.1:5000/rootDesc.xml".to_string(),
        };
        let xml = "<service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>\
                   <controlURL>/upnp/control/WANIPConn1</controlURL></service>";
        let (service, url) = upnp_find_service(xml, &device).unwrap();
        assert!(service.ends_with("WANIPConnection:1"));
        assert_eq!(url, "http://192.168.1.1:5000/upnp/control/WANIPConn1");
        // A control URL pointing anywhere else is refused.
        let hostile = "<service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:2</serviceType>\
                       <controlURL>http://203.0.113.9/evil</controlURL></service>";
        assert!(upnp_find_service(hostile, &device).is_none());
    }

    #[test]
    fn stun_ipv6_reflexive_parses_xor_mapped() {
        let txid = [3u8; 12];
        let real = std::net::Ipv6Addr::from([0x26, 0x07, 0xf8, 0xb0, 0x40, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        let mut mask = [0u8; 16];
        mask[..4].copy_from_slice(&0x2112_a442u32.to_be_bytes());
        mask[4..].copy_from_slice(&txid);
        let mut xored = [0u8; 16];
        for i in 0..16 {
            xored[i] = real.octets()[i] ^ mask[i];
        }
        let mut response = Vec::new();
        response.extend_from_slice(&0x0101u16.to_be_bytes());
        response.extend_from_slice(&24u16.to_be_bytes()); // one attribute: header 4 + value 20
        response.extend_from_slice(&0x2112_a442u32.to_be_bytes());
        response.extend_from_slice(&txid);
        response.extend_from_slice(&0x0020u16.to_be_bytes());
        response.extend_from_slice(&20u16.to_be_bytes());
        response.push(0);
        response.push(2); // IPv6 family
        response.extend_from_slice(&0u16.to_be_bytes());
        response.extend_from_slice(&xored);
        assert_eq!(parse_stun_ipv6_reflexive(&response, &txid), Some(real));
        // Wrong transaction id: not our answer.
        assert!(parse_stun_ipv6_reflexive(&response, &[9u8; 12]).is_none());
        // Link-local reflexive (unroutable) is rejected.
        assert!(!is_global_ipv6(std::net::Ipv6Addr::from([0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1])));
    }

    #[test]
    fn linux_route_hex_parses() {
        // /proc/net/route shows the gateway little-endian: 0101A8C0 = 192.168.1.1.
        let value = u32::from_str_radix("0101A8C0", 16).unwrap();
        assert_eq!(Ipv4Addr::from(value.to_le_bytes()), Ipv4Addr::new(192, 168, 1, 1));
    }
}
