use crate::identity::TrustedDevice;
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use iroh::{EndpointAddr, EndpointId, RelayUrl, SecretKey};
use std::net::SocketAddr;
use std::str::FromStr;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

const SCHEME: &str = "bobpair";
const VERSION: &str = "v2";

/// One-time QR pairing ticket encoded as:
/// `bobpair://v2?id=<endpoint_id>&token=<b64url>&name=<machine_name>[&relay=<url>][&addr=<ip:port>]`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairingTicket {
    pub endpoint_id: EndpointId,
    pub token: String,
    pub machine_name: String,
    pub relay_url: Option<String>,
    pub direct_addrs: Vec<SocketAddr>,
}

impl PairingTicket {
    pub fn generate(
        endpoint_id: EndpointId,
        machine_name: impl Into<String>,
        relay_url: Option<String>,
        direct_addrs: Vec<SocketAddr>,
    ) -> Self {
        // Derive 32 unpredictable bytes using SecretKey::generate() (CSPRNG via rand/getrandom).
        let random_bytes = SecretKey::generate().to_bytes();
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes);
        Self {
            endpoint_id,
            token,
            machine_name: machine_name.into(),
            relay_url,
            direct_addrs,
        }
    }

    pub fn to_url(&self) -> String {
        let mut url = format!(
            "{SCHEME}://{VERSION}?id={}&token={}&name={}",
            self.endpoint_id,
            urlencode(&self.token),
            urlencode(&self.machine_name),
        );
        if let Some(relay) = &self.relay_url {
            url.push_str("&relay=");
            url.push_str(&urlencode(relay));
        }
        for addr in &self.direct_addrs {
            url.push_str("&addr=");
            url.push_str(&urlencode(&addr.to_string()));
        }
        url
    }

    pub fn from_url(url: &str) -> Result<Self> {
        let trimmed = url.trim();
        let rest = trimmed
            .strip_prefix(&format!("{SCHEME}://{VERSION}?"))
            .ok_or_else(|| anyhow!("expected a {SCHEME}://{VERSION} pairing URL"))?;

        let mut id: Option<EndpointId> = None;
        let mut token: Option<String> = None;
        let mut name: Option<String> = None;
        let mut relay_url: Option<String> = None;
        let mut direct_addrs = Vec::new();

        for pair in rest.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair
                .split_once('=')
                .ok_or_else(|| anyhow!("malformed pairing query segment"))?;
            let decoded = urldecode(v)?;
            match k {
                "id" => {
                    id = Some(EndpointId::from_str(&decoded).context("invalid endpoint id")?);
                }
                "token" => token = Some(decoded),
                "name" => name = Some(decoded),
                "relay" => {
                    if !decoded.is_empty() {
                        relay_url = Some(decoded);
                    }
                }
                "addr" => {
                    if let Ok(sock) = decoded.parse::<SocketAddr>() {
                        direct_addrs.push(sock);
                    }
                }
                _ => {}
            }
        }

        let token = token.filter(|t| !t.is_empty()).context("missing token")?;
        Ok(Self {
            endpoint_id: id.context("missing endpoint id")?,
            token,
            machine_name: name.unwrap_or_else(|| "bob host".into()),
            relay_url,
            direct_addrs,
        })
    }

    pub fn to_endpoint_addr(&self) -> Result<EndpointAddr> {
        let mut addr = EndpointAddr::new(self.endpoint_id);
        if let Some(relay) = &self.relay_url {
            let parsed =
                RelayUrl::from_str(relay).context("invalid relay url in pairing ticket")?;
            addr = addr.with_relay_url(parsed);
        }
        for sock in &self.direct_addrs {
            addr = addr.with_ip_addr(*sock);
        }
        Ok(addr)
    }
}

/// Notification sent to a waiting `bob pair` caller once a device pairs.
#[derive(Clone, Debug)]
pub struct PairingEvent {
    pub device: TrustedDevice,
}

/// Host-side single-use pairing slot with expiration.
pub struct ActivePairing {
    pub ticket: PairingTicket,
    pub expires_at: Instant,
    pub notify: Option<oneshot::Sender<PairingEvent>>,
}

impl ActivePairing {
    pub fn new(ticket: PairingTicket, ttl: Duration) -> (Self, oneshot::Receiver<PairingEvent>) {
        let (tx, rx) = oneshot::channel();
        (
            Self {
                ticket,
                expires_at: Instant::now() + ttl,
                notify: Some(tx),
            },
            rx,
        )
    }

    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.expires_at
    }

    pub fn verify_token(&self, candidate: &str) -> bool {
        !self.is_expired() && constant_time_eq(self.ticket.token.as_bytes(), candidate.as_bytes())
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn urldecode(s: &str) -> Result<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = s
                    .get(i + 1..i + 3)
                    .ok_or_else(|| anyhow!("truncated percent-escape"))?;
                let val = u8::from_str_radix(hex, 16).context("invalid percent-escape")?;
                out.push(val);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| anyhow!("invalid utf-8 in pairing url"))
}

pub fn validate_non_empty_token(token: &str) -> Result<()> {
    if token.trim().len() < 16 {
        bail!("pairing token is too short");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_url_roundtrip_with_relay_and_addrs() {
        let id = SecretKey::generate().public();
        let ticket = PairingTicket::generate(
            id,
            "Mirco's MacBook Pro",
            Some("https://euw1-1.relay.n0.iroh-canary.iroh.link/".into()),
            vec!["127.0.0.1:43210".parse().unwrap()],
        );
        let url = ticket.to_url();
        assert!(url.starts_with("bobpair://v2?id="));
        let parsed = PairingTicket::from_url(&url).unwrap();
        assert_eq!(parsed, ticket);
    }

    #[test]
    fn active_pairing_checks_token_and_ttl() {
        let id = SecretKey::generate().public();
        let ticket = PairingTicket::generate(id, "box", None, vec![]);
        let good = ticket.token.clone();
        let (slot, _rx) = ActivePairing::new(ticket, Duration::from_secs(60));
        assert!(slot.verify_token(&good));
        assert!(!slot.verify_token("wrong-token"));
    }
}
