use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkLocalIface {
    pub name: String,
    pub addr: Ipv4Addr,
}

pub fn is_link_local(ip: Ipv4Addr) -> bool {
    ip.is_link_local()
}

pub fn link_local_interfaces(preferred: Option<&str>) -> std::io::Result<Vec<LinkLocalIface>> {
    let found = if_addrs::get_if_addrs()?
        .into_iter()
        .filter_map(|iface| match iface.ip() {
            IpAddr::V4(v4) if is_link_local(v4) => Some(LinkLocalIface {
                name: iface.name,
                addr: v4,
            }),
            _ => None,
        })
        .filter(|i| preferred.is_none_or(|p| p.is_empty() || i.name == p))
        .collect();
    Ok(found)
}

#[derive(Debug, Clone, Default)]
pub struct MotuLink {
    interface: Option<String>,
    addrs: Vec<(String, IpAddr)>,
    lan: HashSet<String>,
}

impl MotuLink {
    pub fn new(interface: Option<&str>, addrs: Vec<(String, IpAddr)>, routes: &str) -> Self {
        let device = |name: &str| name.split(':').next().unwrap_or_default().to_owned();
        Self {
            interface: interface.filter(|i| !i.is_empty()).map(str::to_owned),
            addrs: addrs.into_iter().map(|(n, a)| (device(&n), a)).collect(),
            lan: default_route_interfaces(routes),
        }
    }

    pub fn detect(interface: Option<&str>) -> Self {
        let addrs = if_addrs::get_if_addrs()
            .map(|v| v.into_iter().map(|i| (i.name.clone(), i.ip())).collect())
            .unwrap_or_default();
        #[cfg(target_os = "linux")]
        let routes = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
        #[cfg(not(target_os = "linux"))]
        let routes = String::new();
        Self::new(interface, addrs, &routes)
    }

    pub fn is_local(&self, ip: IpAddr) -> bool {
        self.addrs.iter().any(|(_, a)| *a == ip)
    }

    pub fn carries(&self, source: IpAddr) -> bool {
        let Some((name, _)) = self.addrs.iter().find(|(_, a)| *a == source) else {
            return false;
        };
        match &self.interface {
            Some(wanted) if self.addrs.iter().any(|(n, _)| n == wanted) => name == wanted,
            _ => !self.lan.contains(name),
        }
    }

    pub fn reaches(&self, ip: Ipv4Addr) -> bool {
        source_address(ip).is_some_and(|source| self.carries(source))
    }
}

fn source_address(ip: Ipv4Addr) -> Option<IpAddr> {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((ip, ANNOUNCE_PORT)).ok()?;
    socket.local_addr().ok().map(|a| a.ip())
}

pub fn default_route_interfaces(routes: &str) -> HashSet<String> {
    routes
        .lines()
        .skip(1)
        .filter_map(|line| {
            let cols: Vec<&str> = line.split_whitespace().collect();
            (cols.get(1) == Some(&"00000000") && cols.get(7) == Some(&"00000000"))
                .then(|| cols.first().map(|c| (*c).to_owned()))
                .flatten()
        })
        .collect()
}

pub fn parse_proc_net_arp(text: &str, iface: Option<&str>) -> Vec<Ipv4Addr> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let mut cols = line.split_whitespace();
            let ip: Ipv4Addr = cols.next()?.parse().ok()?;
            let _hw_type = cols.next()?;
            let flags = cols.next()?;
            let _mac = cols.next()?;
            let _mask = cols.next()?;
            let dev = cols.next()?;
            let complete = u32::from_str_radix(flags.trim_start_matches("0x"), 16)
                .map(|f| f != 0)
                .unwrap_or(false);
            let iface_ok = iface.is_none_or(|i| i.is_empty() || i == dev);
            (complete && iface_ok).then_some(ip)
        })
        .collect()
}

pub async fn probe(ip: IpAddr, port: u16, limit: Duration) -> bool {
    matches!(
        timeout(limit, TcpStream::connect(SocketAddr::new(ip, port))).await,
        Ok(Ok(_))
    )
}

pub const ANNOUNCE_PORT: u16 = 1280;
pub const ANNOUNCE_LISTEN: Duration = Duration::from_millis(1500);

fn looks_like_motu(
    fullname: &str,
    addrs: &[IpAddr],
    link: &MotuLink,
    reaches: &dyn Fn(Ipv4Addr) -> bool,
) -> Option<Ipv4Addr> {
    let lower = fullname.to_ascii_lowercase();
    if !(lower.contains("motu") || lower.contains("ultralite")) {
        return None;
    }
    addrs.iter().find_map(|a| match a {
        IpAddr::V4(v4) if is_link_local(*v4) && !link.is_local(*a) && reaches(*v4) => Some(*v4),
        _ => None,
    })
}

pub fn parse_announcement(datagram: &[u8], src: Ipv4Addr) -> Option<Ipv4Addr> {
    if !is_link_local(src) {
        return None;
    }
    let text = std::str::from_utf8(datagram).ok()?;
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    if !json.is_object() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    (lower.contains("ultralite") || lower.contains("motu")).then_some(src)
}

fn announced_candidate(
    datagram: &[u8],
    src: Ipv4Addr,
    link: &MotuLink,
    reaches: &dyn Fn(Ipv4Addr) -> bool,
) -> Option<Ipv4Addr> {
    if link.is_local(IpAddr::V4(src)) {
        return None;
    }
    parse_announcement(datagram, src).filter(|ip| reaches(*ip))
}

pub async fn announcement_discover(
    port: u16,
    limit: Duration,
    link: &MotuLink,
) -> Option<Ipv4Addr> {
    let sock = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).await {
        Ok(s) => s,
        Err(e) => {
            tracing::debug!(port, error = %e, "announcement listener unavailable, skipped");
            return None;
        }
    };
    let deadline = tokio::time::Instant::now() + limit;
    let mut buf = vec![0u8; 2048];
    loop {
        let (n, from) = match tokio::time::timeout_at(deadline, sock.recv_from(&mut buf)).await {
            Ok(Ok(x)) => x,
            Ok(Err(e)) => {
                tracing::debug!(error = %e, "announcement receive failed");
                return None;
            }
            Err(_) => return None,
        };
        let IpAddr::V4(src) = from.ip() else { continue };
        if let Some(data) = buf.get(..n) {
            if let Some(ip) = announced_candidate(data, src, link, &|ip| link.reaches(ip)) {
                return Some(ip);
            }
        }
    }
}

fn mdns_browse_blocking(limit: Duration, link: &MotuLink) -> Option<Ipv4Addr> {
    use mdns_sd::{ServiceDaemon, ServiceEvent};
    let daemon = match ServiceDaemon::new() {
        Ok(d) => d,
        Err(e) => {
            tracing::debug!(error = %e, "mdns daemon unavailable");
            return None;
        }
    };
    let found = (|| {
        let rx = daemon.browse("_http._tcp.local.").ok()?;
        let deadline = std::time::Instant::now() + limit;
        loop {
            let left = deadline.checked_duration_since(std::time::Instant::now())?;
            match rx.recv_timeout(left) {
                Ok(ServiceEvent::ServiceResolved(info)) => {
                    let addrs: Vec<IpAddr> = info
                        .get_addresses()
                        .iter()
                        .map(|a| a.to_ip_addr())
                        .collect();
                    let name = info.get_fullname();
                    if let Some(ip) = looks_like_motu(name, &addrs, link, &|ip| link.reaches(ip)) {
                        return Some(ip);
                    }
                }
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    })();
    let _ = daemon.shutdown();
    found
}

pub async fn mdns_discover(limit: Duration, link: MotuLink) -> Option<Ipv4Addr> {
    tokio::task::spawn_blocking(move || mdns_browse_blocking(limit, &link))
        .await
        .ok()
        .flatten()
}

async fn arp_candidates(iface: Option<&str>) -> Vec<Ipv4Addr> {
    #[cfg(target_os = "linux")]
    {
        match tokio::fs::read_to_string("/proc/net/arp").await {
            Ok(text) => parse_proc_net_arp(&text, iface)
                .into_iter()
                .filter(|ip| is_link_local(*ip))
                .collect(),
            Err(e) => {
                tracing::debug!(error = %e, "cannot read /proc/net/arp");
                Vec::new()
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = iface;
        Vec::new()
    }
}

pub async fn discover(explicit: Option<IpAddr>, port: u16, iface: Option<&str>) -> Vec<IpAddr> {
    if let Some(ip) = explicit {
        return vec![ip];
    }
    let link = MotuLink::detect(iface);
    let (announced, mdns) = tokio::join!(
        announcement_discover(ANNOUNCE_PORT, ANNOUNCE_LISTEN, &link),
        mdns_discover(Duration::from_millis(1500), link.clone()),
    );
    let mut out: Vec<IpAddr> = Vec::new();
    let mut add = |ip: IpAddr, how: &str| {
        if !link.is_local(ip) && !out.contains(&ip) {
            tracing::info!(%ip, how, "MOTU candidate");
            out.push(ip);
        }
    };
    if let Some(ip) = announced {
        add(IpAddr::V4(ip), "announcement");
    }
    if let Some(ip) = mdns {
        add(IpAddr::V4(ip), "mDNS");
    }
    for found in arp_candidates(iface).await {
        let ip = IpAddr::V4(found);
        if !link.is_local(ip)
            && link.reaches(found)
            && probe(ip, port, Duration::from_millis(500)).await
        {
            add(ip, "ARP + probe");
        }
    }
    if out.is_empty() {
        tracing::debug!("MOTU discovery found nothing");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_local_range() {
        assert!(is_link_local(Ipv4Addr::new(169, 254, 254, 1)));
        assert!(!is_link_local(Ipv4Addr::new(192, 0, 2, 10)));
        assert!(!is_link_local(Ipv4Addr::LOCALHOST));
    }

    #[test]
    fn enumeration_does_not_fail() {
        assert!(link_local_interfaces(None).is_ok());
        assert!(link_local_interfaces(Some("definitely-not-an-iface")).is_ok_and(|v| v.is_empty()));
        let link = MotuLink::detect(None);
        assert!(link.is_local(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert_eq!(
            source_address(Ipv4Addr::LOCALHOST),
            Some(IpAddr::V4(Ipv4Addr::LOCALHOST))
        );
    }

    const ROUTES: &str = "\
Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask
eth0\t00000000\t010200C0\t0003\t0\t0\t100\t00000000
eth0\t0000FEA9\t00000000\t0001\t0\t0\t1000\t0000FFFF
usb0\t0000FEA9\t00000000\t0001\t0\t0\t0\t0000FFFF
";

    const LAN: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10));
    const LAN_ALIAS: IpAddr = IpAddr::V4(Ipv4Addr::new(169, 254, 3, 3));
    const CARD: IpAddr = IpAddr::V4(Ipv4Addr::new(169, 254, 254, 1));
    const SPARE: IpAddr = IpAddr::V4(Ipv4Addr::new(169, 254, 8, 8));

    fn host(interface: Option<&str>) -> MotuLink {
        let addrs = [
            ("eth0", LAN),
            ("eth0:avahi", LAN_ALIAS),
            ("usb0", CARD),
            ("eth7", SPARE),
        ];
        MotuLink::new(
            interface,
            addrs.map(|(n, a)| (n.to_owned(), a)).to_vec(),
            ROUTES,
        )
    }

    #[test]
    fn default_route_marks_the_lan_interface() {
        assert_eq!(
            default_route_interfaces(ROUTES),
            HashSet::from(["eth0".to_owned()])
        );
        assert!(default_route_interfaces("").is_empty());
    }

    #[test]
    fn a_named_motu_interface_is_the_only_one_that_carries_candidates() {
        let link = host(Some("usb0"));
        assert!(link.carries(CARD));
        assert!(!link.carries(SPARE));
        assert!(!link.carries(LAN));
        assert!(!link.carries(LAN_ALIAS));
    }

    #[test]
    fn without_a_present_motu_interface_the_lan_carries_no_candidate() {
        for link in [host(None), host(Some("")), host(Some("absent0"))] {
            assert!(link.carries(CARD));
            assert!(link.carries(SPARE));
            assert!(!link.carries(LAN));
            assert!(!link.carries(LAN_ALIAS));
            assert!(!link.carries(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 1))));
        }
    }

    #[test]
    fn candidates_off_the_motu_link_are_dropped() {
        let link = host(Some("usb0"));
        let device = Ipv4Addr::new(169, 254, 5, 9);
        let addrs = [IpAddr::V4(device)];
        let name = "UltraLite._http._tcp.local.";
        assert_eq!(announced_candidate(ANN, device, &link, &|_| false), None);
        assert_eq!(
            announced_candidate(ANN, device, &link, &|_| true),
            Some(device)
        );
        assert_eq!(looks_like_motu(name, &addrs, &link, &|_| false), None);
        assert_eq!(
            looks_like_motu(name, &addrs, &link, &|_| true),
            Some(device)
        );
        let other = Ipv4Addr::new(169, 254, 6, 6);
        let both = [IpAddr::V4(device), IpAddr::V4(other)];
        assert_eq!(
            looks_like_motu(name, &both, &link, &|ip| ip == other),
            Some(other)
        );
    }

    const ARP: &str = "\
IP address       HW type     Flags       HW address            Mask     Device
169.254.10.2     0x1         0x2         02:00:00:00:00:01     *        usb0
192.0.2.7        0x1         0x2         02:00:00:00:00:02     *        eth0
169.254.99.9     0x1         0x0         00:00:00:00:00:00     *        usb0
garbage line
169.254.20.3     0x1         0x6         02:00:00:00:00:03     *        eth0
";

    #[test]
    fn arp_all_complete_entries() {
        assert_eq!(
            parse_proc_net_arp(ARP, None),
            vec![
                Ipv4Addr::new(169, 254, 10, 2),
                Ipv4Addr::new(192, 0, 2, 7),
                Ipv4Addr::new(169, 254, 20, 3)
            ]
        );
    }

    #[test]
    fn arp_interface_filter() {
        assert_eq!(
            parse_proc_net_arp(ARP, Some("usb0")),
            vec![Ipv4Addr::new(169, 254, 10, 2)]
        );
        assert_eq!(parse_proc_net_arp(ARP, Some("")).len(), 3);
        assert!(parse_proc_net_arp(ARP, Some("nope")).is_empty());
        assert!(parse_proc_net_arp("", None).is_empty());
    }

    #[test]
    fn mdns_heuristic() {
        let ll = [IpAddr::V4(Ipv4Addr::new(169, 254, 1, 2))];
        let other = [IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1))];
        let motu = |name: &str, addrs: &[IpAddr]| {
            looks_like_motu(name, addrs, &MotuLink::default(), &|_| true)
        };
        assert!(motu("cuemix-web._http._tcp.local.", &ll).is_none());
        assert!(motu("x._http._tcp.local.", &ll).is_none());
        assert!(motu("UltraLite-mk5._http._tcp.local.", &other).is_none());
        assert!(motu("UltraLite-mk5._http._tcp.local.", &ll).is_some());
        assert!(motu("my-MOTU._http._tcp.local.", &ll).is_some());
        assert!(motu("printer._http._tcp.local.", &other).is_none());
    }

    #[test]
    fn mdns_excludes_local_addresses() {
        let own = Ipv4Addr::new(169, 254, 254, 1);
        let local = MotuLink::new(None, vec![("usb0".to_owned(), IpAddr::V4(own))], "");
        let addrs = [IpAddr::V4(own), IpAddr::V4(Ipv4Addr::new(169, 254, 7, 7))];
        let motu = |addrs: &[IpAddr]| {
            looks_like_motu("UltraLite._http._tcp.local.", addrs, &local, &|_| true)
        };
        assert_eq!(motu(&addrs), Some(Ipv4Addr::new(169, 254, 7, 7)));
        assert!(motu(&addrs[..1]).is_none());
    }

    const ANN: &[u8] = br#"{"uid":"0001f2","name":"UltraLite-mk5","ip":"169.254.5.9","model":"UltraLite-mk5","version":"2.0.8","interval":2000}"#;

    #[test]
    fn announcement_parser() {
        let src = Ipv4Addr::new(169, 254, 5, 9);
        assert_eq!(parse_announcement(ANN, src), Some(src));
        assert_eq!(parse_announcement(br#"{"name":"MOTU 8A"}"#, src), Some(src));
        assert_eq!(parse_announcement(ANN, Ipv4Addr::new(192, 0, 2, 9)), None);
        assert_eq!(parse_announcement(b"UltraLite", src), None);
        assert_eq!(parse_announcement(br#"["UltraLite"]"#, src), None);
        assert_eq!(parse_announcement(br#"{"name":"printer"}"#, src), None);
        assert_eq!(parse_announcement(&[0xff, 0xfe, 0x7b], src), None);
        assert_eq!(parse_announcement(b"", src), None);
    }

    #[tokio::test]
    async fn announcement_listener_never_fails_hard() {
        let Ok(held) = UdpSocket::bind("0.0.0.0:0").await else {
            return;
        };
        let port = held.local_addr().map(|a| a.port()).unwrap_or(0);
        let link = MotuLink::default();
        let r = announcement_discover(port, Duration::from_millis(100), &link).await;
        assert!(r.is_none());
        drop(held);
        let r = announcement_discover(port, Duration::from_millis(100), &link).await;
        assert!(r.is_none());
    }

    #[tokio::test]
    async fn probe_and_explicit_discovery() {
        let Ok(l) = tokio::net::TcpListener::bind("127.0.0.1:0").await else {
            return;
        };
        let port = l.local_addr().map(|a| a.port()).unwrap_or(0);
        let lo = IpAddr::V4(Ipv4Addr::LOCALHOST);
        assert!(probe(lo, port, Duration::from_secs(1)).await);
        drop(l);
        assert!(!probe(lo, port, Duration::from_millis(300)).await);
        assert_eq!(discover(Some(lo), port, None).await, vec![lo]);
    }
}
