use std::net::{IpAddr, Ipv4Addr};

/// An address range such as 10.0.0.0/8.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cidr(IpAddr, u8);

impl Cidr {
    pub fn parse(s: &str) -> Option<Self> {
        let (a, l) = s.trim().split_once('/').map_or((s.trim(), None), |(a, l)| (a, Some(l)));
        let a: IpAddr = a.parse().ok()?;
        let max = if a.is_ipv4() { 32 } else { 128 };
        let l = l.map_or(Some(max), |l| l.parse().ok())?;
        (l <= max).then_some(Self(a, l))
    }
    pub fn contains(&self, ip: IpAddr) -> bool {
        let same = |a: u128, b: u128, width: u32| {
            self.1 == 0 || (a ^ b) >> (width - u32::from(self.1)) == 0
        };
        match (self.0, ip) {
            (IpAddr::V4(a), IpAddr::V4(b)) => same(a.to_bits().into(), b.to_bits().into(), 32),
            (IpAddr::V6(a), IpAddr::V6(b)) => same(a.to_bits(), b.to_bits(), 128),
            _ => false,
        }
    }
}

/// IPv4 clients of a dual-stack socket arrive as ::ffff:a.b.c.d.
pub fn canonical(ip: IpAddr) -> IpAddr {
    ip.to_canonical()
}

/// https://www.cloudflare.com/ips/
const CLOUDFLARE: &[&str] = &[
    "173.245.48.0/20",
    "103.21.244.0/22",
    "103.22.200.0/22",
    "103.31.4.0/22",
    "141.101.64.0/18",
    "108.162.192.0/18",
    "190.93.240.0/20",
    "188.114.96.0/20",
    "197.234.240.0/22",
    "198.41.128.0/17",
    "162.158.0.0/15",
    "104.16.0.0/13",
    "104.24.0.0/14",
    "172.64.0.0/13",
    "131.0.72.0/22",
    "2400:cb00::/32",
    "2606:4700::/32",
    "2803:f800::/32",
    "2405:b500::/32",
    "2405:8100::/32",
    "2a06:98c0::/29",
    "2c0f:f248::/32",
];
pub fn is_cloudflare(ip: IpAddr) -> bool {
    static R: std::sync::LazyLock<Vec<Cidr>> =
        std::sync::LazyLock::new(|| CLOUDFLARE.iter().filter_map(|c| Cidr::parse(c)).collect());
    R.iter().any(|c| c.contains(ip))
}

/// The visitor's address. Cloudflare's header counts only when the connection
/// really comes from Cloudflare; anyone else could write whatever they like.
pub fn client_ip(peer: IpAddr, headers: &hyper::HeaderMap) -> IpAddr {
    if !is_cloudflare(peer) {
        return peer;
    }
    headers
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok()?.parse().ok())
        .map_or(peer, canonical)
}

/// Removes what visitors could use to pretend to be somebody else. hosty is not
/// fooled by these headers, but an app might read them. `direct` means that the
/// request did not come through Cloudflare.
pub fn drop_forged(headers: &mut hyper::HeaderMap, direct: bool) {
    let forged: Vec<_> = headers
        .keys()
        .filter(|k| {
            let k = k.as_str();
            matches!(k, "forwarded" | "x-client-ip" | "x-cluster-client-ip" | "x-original-forwarded-for" | "x-forwarded-port" | "fastly-client-ip")
                || direct && (k.starts_with("cf-") || k == "true-client-ip")
        })
        .cloned()
        .collect();
    for k in forged {
        headers.remove(k);
    }
}

/// Lower-case hostname without port, or None if it is not a plausible one.
pub fn clean_host(h: &str) -> Option<String> {
    let h = h.trim().trim_end_matches('.').to_ascii_lowercase();
    let ok = h.len() <= 253
        && h.contains('.')
        && h.parse::<Ipv4Addr>().is_err()
        && h.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    ok.then_some(h)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges() {
        let c = Cidr::parse("104.16.0.0/13").unwrap();
        assert!(c.contains("104.23.255.255".parse().unwrap()));
        assert!(!c.contains("104.24.0.0".parse().unwrap()));
        assert!(Cidr::parse("0.0.0.0/0").unwrap().contains("8.8.8.8".parse().unwrap()));
        assert!(Cidr::parse("1.2.3.4").unwrap().contains("1.2.3.4".parse().unwrap()));
        assert!(Cidr::parse("1.2.3.4/33").is_none());
        assert_eq!(CLOUDFLARE.len(), CLOUDFLARE.iter().filter_map(|c| Cidr::parse(c)).count());
    }
    #[test]
    fn forged_cloudflare_header_is_ignored() {
        let mut h = hyper::HeaderMap::new();
        h.insert("cf-connecting-ip", "9.9.9.9".parse().unwrap());
        let evil: IpAddr = "5.5.5.5".parse().unwrap();
        assert_eq!(client_ip(evil, &h), evil);
        assert_eq!(client_ip("104.16.1.1".parse().unwrap(), &h).to_string(), "9.9.9.9");
    }
    #[test]
    fn forged_headers_do_not_reach_apps() {
        let left = |direct| {
            let mut h = hyper::HeaderMap::new();
            for k in ["cf-connecting-ip", "cf-ipcountry", "true-client-ip", "x-client-ip", "forwarded", "accept"] {
                h.append(k, "9.9.9.9".parse().unwrap());
                h.append(k, "8.8.8.8".parse().unwrap());
            }
            drop_forged(&mut h, direct);
            let mut k: Vec<_> = h.keys().map(|k| k.as_str().to_owned()).collect();
            k.sort();
            k
        };
        assert_eq!(left(true), ["accept"]);
        assert_eq!(left(false), ["accept", "cf-connecting-ip", "cf-ipcountry", "true-client-ip"]);
    }
    #[test]
    fn hosts() {
        assert_eq!(clean_host("Example.COM.").as_deref(), Some("example.com"));
        for bad in ["localhost", "1.2.3.4", "a b.com", "-a.com", "x..y", "a.com/x"] {
            assert!(clean_host(bad).is_none(), "{bad}");
        }
    }
}
