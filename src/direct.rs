//! Optional direct Minecraft access through automatic UPnP port mapping.
//!
//! This is deliberately separate from the Tailcat community flow. It does not
//! create a tunnel or a registry entry. The router must support UPnP IGD; a
//! successful mapping does not guarantee reachability through CGNAT or a
//! firewall. Minecraft online-mode and the server whitelist remain the access
//! control layer.

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use reqwest::{Client, Url};
use tokio::{net::UdpSocket, time::timeout};

const SSDP_ADDRESS: &str = "239.255.255.250:1900";
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(6);
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const LEASE_SECONDS: u32 = 3600;
const RENEW_AFTER: Duration = Duration::from_secs(1800);

/// One active UPnP mapping. Cloning shares the renewal timestamp.
#[derive(Clone)]
pub struct Session {
    client: Client,
    control_url: Url,
    service_type: String,
    local_ip: Ipv4Addr,
    external_ip: Ipv4Addr,
    port: u16,
    last_renew: Arc<Mutex<Instant>>,
}

impl Session {
    pub fn address(&self) -> String {
        format!("{}:{}", self.external_ip, self.port)
    }

    pub fn renew_due(&self) -> bool {
        self.last_renew
            .lock()
            .map(|last| last.elapsed() >= RENEW_AFTER)
            .unwrap_or(false)
    }

    pub async fn renew(&self) -> Result<()> {
        self.add_mapping().await?;
        if let Ok(mut last) = self.last_renew.lock() {
            *last = Instant::now();
        }
        Ok(())
    }

    pub async fn stop(&self) -> Result<()> {
        let body = format!(
            "<NewExternalPort>{}</NewExternalPort><NewProtocol>TCP</NewProtocol>",
            self.port
        );
        post_soap(
            &self.client,
            &self.control_url,
            &self.service_type,
            "RemovePortMapping",
            body,
        )
        .await
        .context("cannot remove the UPnP port mapping")?;
        Ok(())
    }

    async fn add_mapping(&self) -> Result<()> {
        let body = format!(
            concat!(
                "<NewRemoteHost></NewRemoteHost>",
                "<NewExternalPort>{port}</NewExternalPort>",
                "<NewProtocol>TCP</NewProtocol>",
                "<NewInternalPort>{port}</NewInternalPort>",
                "<NewInternalClient>{local_ip}</NewInternalClient>",
                "<NewEnabled>1</NewEnabled>",
                "<NewPortMappingDescription>AetherPanel direct</NewPortMappingDescription>",
                "<NewLeaseDuration>{lease}</NewLeaseDuration>"
            ),
            port = self.port,
            local_ip = self.local_ip,
            lease = LEASE_SECONDS
        );
        post_soap(
            &self.client,
            &self.control_url,
            &self.service_type,
            "AddPortMapping",
            body,
        )
        .await
        .context("cannot create the UPnP port mapping")?;
        Ok(())
    }
}

/// Discover an IGD gateway, create a TCP mapping and return its public address.
pub async fn start(port: u16) -> Result<Session> {
    if port == 0 {
        bail!("the Minecraft port cannot be zero");
    }
    let client = Client::builder()
        .timeout(HTTP_TIMEOUT)
        .user_agent(concat!("AetherPanel/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("cannot create the UPnP HTTP client")?;
    let (description_url, local_ip) = discover_gateway().await?;
    let description = client
        .get(description_url.clone())
        .send()
        .await
        .context("cannot download the UPnP device description")?
        .error_for_status()
        .context("the UPnP device description returned an error")?
        .text()
        .await
        .context("cannot read the UPnP device description")?;
    let service = find_service(&description).context(
        "the router did not advertise a WANIPConnection or WANPPPConnection service",
    )?;
    let control_url = description_url
        .join(&service.control_url)
        .context("invalid UPnP control URL")?;
    let response = post_soap(
        &client,
        &control_url,
        &service.service_type,
        "GetExternalIPAddress",
        String::new(),
    )
    .await
    .context("cannot ask the router for its external IP")?;
    let external_ip = xml_tag_text(&response, "NewExternalIPAddress")
        .context("the router returned no external IP address")?
        .parse::<Ipv4Addr>()
        .context("the router returned an invalid external IP address")?;
    if external_ip.is_unspecified() || external_ip.is_loopback() {
        bail!("the router returned an unusable external IP address: {external_ip}");
    }

    let session = Session {
        client,
        control_url,
        service_type: service.service_type,
        local_ip,
        external_ip,
        port,
        last_renew: Arc::new(Mutex::new(Instant::now())),
    };
    session.add_mapping().await?;
    Ok(session)
}

async fn discover_gateway() -> Result<(Url, Ipv4Addr)> {
    let socket = UdpSocket::bind(("0.0.0.0", 0))
        .await
        .context("cannot open the UPnP discovery socket")?;
    let request = concat!(
        "M-SEARCH * HTTP/1.1\r\n",
        "HOST: 239.255.255.250:1900\r\n",
        "MAN: \"ssdp:discover\"\r\n",
        "MX: 2\r\n",
        "ST: ssdp:all\r\n\r\n"
    );
    socket
        .send_to(request.as_bytes(), SSDP_ADDRESS)
        .await
        .context("cannot send the UPnP discovery request")?;

    let deadline = Instant::now() + DISCOVERY_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            bail!("no UPnP gateway answered; enable UPnP on the router or use another network");
        }
        let mut buffer = [0_u8; 16 * 1024];
        let (length, peer) = match timeout(remaining, socket.recv_from(&mut buffer)).await {
            Ok(result) => result.context("UPnP discovery failed")?,
            Err(_) => bail!("UPnP discovery timed out"),
        };
        let response = String::from_utf8_lossy(&buffer[..length]);
        let Some(location) = header_value(&response, "LOCATION") else {
            continue;
        };
        let description_url = Url::parse(location.trim())
            .with_context(|| format!("invalid UPnP description URL: {location}"))?;
        // Connecting the UDP socket learns the local interface used to reach
        // the gateway, which is the address routers expect in AddPortMapping.
        socket.connect(peer).await.context("cannot identify the local interface")?;
        let local = socket.local_addr().context("cannot read the local interface")?;
        let SocketAddr::V4(local) = local else {
            bail!("UPnP discovery requires an IPv4 local interface");
        };
        return Ok((description_url, *local.ip()));
    }
}

fn header_value(response: &str, name: &str) -> Option<String> {
    response.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim()
            .eq_ignore_ascii_case(name)
            .then(|| value.trim().to_string())
    })
}

struct Service {
    control_url: String,
    service_type: String,
}

fn find_service(xml: &str) -> Option<Service> {
    let mut offset = 0;
    while let Some(relative) = xml[offset..].find("<service") {
        let start = offset + relative;
        let Some(end_relative) = xml[start..].find("</service>") else {
            return None;
        };
        let end = start + end_relative + "</service>".len();
        let block = &xml[start..end];
        let Some(service_type) = xml_tag_text(block, "serviceType") else {
            offset = end;
            continue;
        };
        if (service_type.contains("WANIPConnection") || service_type.contains("WANPPPConnection"))
            && let Some(control_url) = xml_tag_text(block, "controlURL")
        {
            return Some(Service {
                control_url,
                service_type,
            });
        }
        offset = end;
    }
    None
}

fn xml_tag_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut search_from = 0;
    while let Some(relative) = xml[search_from..].find(&open) {
        let start = search_from + relative + open.len();
        let after_name = &xml[start..];
        let valid_name = after_name.starts_with('>')
            || after_name.chars().next().is_some_and(char::is_whitespace);
        if !valid_name {
            search_from = start;
            continue;
        }
        let content_start = start + after_name.find('>')? + 1;
        let content_end = xml[content_start..].find(&close)? + content_start;
        return Some(xml_unescape(xml[content_start..content_end].trim()));
    }
    None
}

fn xml_unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

async fn post_soap(
    client: &Client,
    control_url: &Url,
    service_type: &str,
    action: &str,
    body: String,
) -> Result<String> {
    let envelope = format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>",
            "<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" ",
            "s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">",
            "<s:Body><u:{action} xmlns:u=\"{service_type}\">{body}</u:{action}>",
            "</s:Body></s:Envelope>"
        ),
        action = action,
        service_type = service_type,
        body = body
    );
    let response = client
        .post(control_url.clone())
        .header(reqwest::header::CONTENT_TYPE, "text/xml; charset=\"utf-8\"")
        .header("SOAPAction", format!("\"{service_type}#{action}\""))
        .body(envelope)
        .send()
        .await
        .with_context(|| format!("UPnP {action} request failed"))?
        .error_for_status()
        .with_context(|| format!("UPnP {action} returned an HTTP error"))?;
    let text = response
        .text()
        .await
        .with_context(|| format!("cannot read the UPnP {action} response"))?;
    if text.contains("<s:Fault") || text.contains("<SOAP-ENV:Fault") {
        bail!("UPnP {action} returned a SOAP fault: {}", xml_unescape(&text));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::{find_service, header_value, xml_tag_text};

    #[test]
    fn reads_ssdp_headers_case_insensitively() {
        let response = "HTTP/1.1 200 OK\r\nlocation: http://192.168.1.1/root.xml\r\n\r\n";
        assert_eq!(
            header_value(response, "LOCATION").as_deref(),
            Some("http://192.168.1.1/root.xml")
        );
    }

    #[test]
    fn finds_the_wan_control_service() {
        let xml = r#"<root><device><serviceList>
            <service><serviceType>urn:schemas-upnp-org:service:LANHostConfigManagement:1</serviceType>
            <controlURL>/lan</controlURL></service>
            <service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
            <controlURL>/upnp/control</controlURL></service>
            </serviceList></device></root>"#;
        let service = find_service(xml).unwrap();
        assert_eq!(service.control_url, "/upnp/control");
        assert!(service.service_type.ends_with("WANIPConnection:1"));
    }

    #[test]
    fn parses_and_unescapes_simple_xml_fields() {
        assert_eq!(
            xml_tag_text("<NewExternalIPAddress>192.0.2.10</NewExternalIPAddress>", "NewExternalIPAddress")
                .as_deref(),
            Some("192.0.2.10")
        );
        assert_eq!(xml_tag_text("<controlURL>/a?x=1&amp;y=2</controlURL>", "controlURL").as_deref(), Some("/a?x=1&y=2"));
    }
}
