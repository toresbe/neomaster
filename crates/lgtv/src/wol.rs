//! Wake-on-LAN: the magic packet that wakes an LG TV from standby (with "Turn on via Wi-Fi" /
//! "Turn on via LAN" enabled in its settings).

use std::net::{Ipv4Addr, SocketAddr};

/// A MAC address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mac(pub [u8; 6]);

impl std::str::FromStr for Mac {
    type Err = String;
    /// `aa:bb:cc:dd:ee:ff` or `aa-bb-cc-dd-ee-ff`.
    fn from_str(s: &str) -> Result<Mac, String> {
        let parts: Vec<&str> = s.trim().split([':', '-']).collect();
        if parts.len() != 6 {
            return Err(format!("{s:?}: expected six hex bytes"));
        }
        let mut mac = [0u8; 6];
        for (b, p) in mac.iter_mut().zip(parts) {
            *b = u8::from_str_radix(p, 16).map_err(|_| format!("{s:?}: {p:?} is not a hex byte"))?;
        }
        Ok(Mac(mac))
    }
}

impl std::fmt::Display for Mac {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let m = self.0;
        write!(f, "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
    }
}

/// Six 0xff bytes, then the MAC sixteen times.
pub fn magic_packet(mac: Mac) -> [u8; 102] {
    let mut p = [0xffu8; 102];
    for i in 0..16 {
        p[6 + i * 6..12 + i * 6].copy_from_slice(&mac.0);
    }
    p
}

/// Send the magic packet to `broadcast` on UDP port 9 (255.255.255.255 on the TV's own subnet,
/// or that subnet's directed broadcast if the router forwards it), and to `unicast` if given (a
/// router that still has the TV in its ARP table delivers that one across subnets).
pub async fn wake_to(mac: Mac, broadcast: Ipv4Addr, unicast: Option<Ipv4Addr>) -> std::io::Result<()> {
    let sock = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    sock.set_broadcast(true)?;
    let p = magic_packet(mac);
    for _ in 0..3 {
        sock.send_to(&p, SocketAddr::from((broadcast, 9))).await?;
        if let Some(ip) = unicast {
            let _ = sock.send_to(&p, SocketAddr::from((ip, 9))).await;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints() {
        let m: Mac = "A8-23-FE-01-02-0f".parse().unwrap();
        assert_eq!(m.0, [0xa8, 0x23, 0xfe, 0x01, 0x02, 0x0f]);
        assert_eq!(m.to_string(), "a8:23:fe:01:02:0f");
        assert!("a8:23:fe:01:02".parse::<Mac>().is_err());
        assert!("a8:23:fe:01:02:zz".parse::<Mac>().is_err());
    }

    #[test]
    fn packet_layout() {
        let m = Mac([1, 2, 3, 4, 5, 6]);
        let p = magic_packet(m);
        assert_eq!(&p[..6], &[0xff; 6]);
        assert_eq!(&p[6..12], &[1, 2, 3, 4, 5, 6]);
        assert_eq!(&p[96..102], &[1, 2, 3, 4, 5, 6]);
    }
}
