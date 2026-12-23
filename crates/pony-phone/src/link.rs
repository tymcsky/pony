use std::{fmt, str::FromStr};

use iroh::{EndpointAddr, EndpointId, TransportAddr};

const START: &str = "pony://pair/";
/// Each address makes the QR code larger. The phone finds the computer by its key as well.
const MAX_ADDRESSES: usize = 5;

/// What a phone needs to find a computer and to be let in.
#[derive(Clone, PartialEq, Eq)]
pub struct Link {
    pub computer: EndpointAddr,
    /// Works once.
    pub code: String,
}

/// The addresses as text, without those that only work on the computer itself.
pub(crate) fn addresses(computer: &EndpointAddr) -> Vec<String> {
    let useful = |addr: &&TransportAddr| match addr {
        TransportAddr::Ip(ip) => match ip.ip() {
            std::net::IpAddr::V4(ip) => !ip.is_loopback() && !ip.is_link_local(),
            std::net::IpAddr::V6(ip) => !ip.is_loopback() && !ip.is_unicast_link_local(),
        },
        TransportAddr::Relay(_) => true,
        _ => false,
    };
    let addresses = computer.addrs.iter().filter(useful);
    addresses
        .take(MAX_ADDRESSES)
        .map(|addr| match addr {
            TransportAddr::Relay(url) => url.to_string(),
            TransportAddr::Ip(ip) => ip.to_string(),
            other => other.to_string(),
        })
        .collect()
}

pub(crate) fn address(id: EndpointId, at: &[String]) -> EndpointAddr {
    let mut computer = EndpointAddr::new(id);
    for text in at {
        if let Ok(ip) = text.parse() {
            computer = computer.with_ip_addr(ip);
        } else if text.starts_with("http")
            && let Ok(url) = text.parse()
        {
            computer = computer.with_relay_url(url);
        }
    }
    computer
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{START}{}/{}", self.computer.id, self.code)?;
        for (index, at) in addresses(&self.computer).into_iter().enumerate() {
            write!(f, "{}at={at}", if index == 0 { '?' } else { '&' })?;
        }
        Ok(())
    }
}

/// The code must not end up in a log.
impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Link({})", self.computer.id.fmt_short())
    }
}

impl FromStr for Link {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let parse = || {
            let rest = text.trim().strip_prefix(START)?;
            let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
            let (id, code) = path.split_once('/')?;
            let is_code = code.len() == 32 && code.bytes().all(|b| b.is_ascii_hexdigit());
            let at = query.split('&').filter_map(|part| part.strip_prefix("at="));
            let at: Vec<String> = at.map(Into::into).collect();
            is_code.then_some(Link {
                computer: address(id.parse().ok()?, &at),
                code: code.into(),
            })
        };
        parse().ok_or_else(|| "This is not a code for pairing with Pony.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::SecretKey;

    #[test]
    fn links_can_be_read_back() {
        let id = SecretKey::from_bytes(&[7; 32]).public();
        let at = [
            "192.168.1.5:4000",
            "[2001:db8::1]:4000",
            "https://relay.example./",
        ];
        let at = at.map(String::from);
        let link = Link {
            computer: address(id, &at),
            code: "0123456789abcdef0123456789abcdef".into(),
        };
        assert_eq!(link.computer.addrs.len(), 3);
        let text = link.to_string();
        assert!(text.starts_with("pony://pair/"), "{text}");
        assert!(text.parse::<Link>().unwrap() == link);
        assert!(!format!("{link:?}").contains("0123456789abcdef"));
    }

    #[test]
    fn other_codes_are_refused() {
        let id = SecretKey::from_bytes(&[7; 32]).public();
        for text in [
            "",
            "https://example.com",
            "pony://pair/",
            &format!("pony://pair/{id}/12"),
        ] {
            assert!(text.parse::<Link>().is_err(), "{text}");
        }
    }

    #[test]
    fn addresses_that_only_work_on_the_computer_are_left_out() {
        let id = SecretKey::from_bytes(&[7; 32]).public();
        let at = ["127.0.0.1:1", "169.254.1.1:1", "10.0.0.2:1"].map(String::from);
        assert_eq!(addresses(&address(id, &at)), ["10.0.0.2:1"]);
    }
}
