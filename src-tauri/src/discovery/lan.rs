//! Finding each other again on whatever network the two now share.
//!
//! The phone remembers the address it paired with, and that changes when we
//! move between Wi-Fi and a USB cable (tethering). The phone looks for known
//! PCs with OPPO's "SDP": HTTP-like datagrams on UDP 10150, to the group
//! 239.255.255.250. A `QUERY` asks who is there; an `ANNOUNCE` says where a
//! device is, and the phone's `LanPersistentConnectManager` updates the
//! address of a PC it knows by its id. So we answer queries, and announce
//! ourselves while no phone is connected.
//!
//! None of this lets anyone in: connecting still takes the pairing handshake.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Mutex;
use std::time::Duration;

use tokio::net::UdpSocket;
use tokio::time::Instant;

const PORT: u16 = 10150;
const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const TICK: Duration = Duration::from_secs(3);
/// After a disconnect or a network change, announce at every tick for this
/// long; then only every `SLOW`.
const EAGER: Duration = Duration::from_secs(60);
const SLOW: Duration = Duration::from_secs(15);

/// Where the phone was last connected from.
static LAST_PHONE: Mutex<Option<Ipv4Addr>> = Mutex::new(None);
/// Our own address on the current data channel.
static OUR_END: Mutex<Option<IpAddr>> = Mutex::new(None);

/// A real network interface (Wi-Fi, Ethernet, USB) with a private address.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Iface {
    name: String,
    ip: Ipv4Addr,
}

fn interfaces() -> Vec<Iface> {
    let mut out = Vec::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `head` with a list we only read, then free once.
    unsafe {
        if libc::getifaddrs(&mut head) != 0 {
            return out;
        }
        let mut p = head;
        while let Some(a) = p.as_ref() {
            p = a.ifa_next;
            if a.ifa_addr.is_null() || (*a.ifa_addr).sa_family != libc::AF_INET as libc::sa_family_t || a.ifa_flags & libc::IFF_UP as u32 == 0 {
                continue;
            }
            let sin = a.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned();
            let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
            let name = std::ffi::CStr::from_ptr(a.ifa_name).to_string_lossy().into_owned();
            // `device` exists for hardware only: no VPNs, containers or bridges.
            if ip.is_private() && sys(&name).join("device").exists() {
                out.push(Iface { name, ip });
            }
        }
        libc::freeifaddrs(head);
    }
    out
}

fn sys(name: &str) -> std::path::PathBuf {
    std::path::Path::new("/sys/class/net").join(name)
}

/// Whether the interface hangs off the USB bus and isn't a Wi-Fi stick:
/// that is, a tethered phone (or a USB network adapter).
fn is_cable(name: &str) -> bool {
    !sys(name).join("wireless").exists()
        && std::fs::canonicalize(sys(name).join("device")).is_ok_and(|p| p.components().any(|c| c.as_os_str().to_string_lossy().starts_with("usb")))
}

/// "usb" or "wifi": how the connection with this local address runs.
pub fn link_kind(local: IpAddr) -> &'static str {
    if interfaces().iter().any(|i| IpAddr::V4(i.ip) == local && is_cable(&i.name)) { "usb" } else { "wifi" }
}

/// The phone's data channel is up between these addresses.
pub fn connected(peer: IpAddr, local: IpAddr) {
    if let IpAddr::V4(ip) = peer {
        *LAST_PHONE.lock().unwrap_or_else(|p| p.into_inner()) = Some(ip);
    }
    *OUR_END.lock().unwrap_or_else(|p| p.into_inner()) = Some(local);
}

/// The default gateway of an interface, from the text of /proc/net/route.
/// On a tethering cable that is the phone itself.
fn gateway(routes: &str, name: &str) -> Option<Ipv4Addr> {
    routes.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 3 || f[0] != name || f[1] != "00000000" {
            return None;
        }
        // Printed as the native-endian value of a network-order field.
        let ip = Ipv4Addr::from(u32::from_str_radix(f[2], 16).ok()?.to_ne_bytes());
        (!ip.is_unspecified()).then_some(ip)
    })
}

fn is_query(msg: &[u8]) -> bool {
    msg.starts_with(b"QUERY * HTTP/1.1\r\n") && std::str::from_utf8(msg).is_ok_and(|t| t.lines().any(|l| l == "MAN: \"sdp/1\""))
}

/// Send multicast from this interface.
fn multicast_from(s: &UdpSocket, ip: Ipv4Addr) {
    use std::os::fd::AsRawFd;
    let a = libc::in_addr { s_addr: u32::from(ip).to_be() };
    // SAFETY: setsockopt on our own socket with a valid in_addr.
    unsafe {
        libc::setsockopt(s.as_raw_fd(), libc::IPPROTO_IP, libc::IP_MULTICAST_IF, (&a as *const libc::in_addr).cast(), std::mem::size_of::<libc::in_addr>() as libc::socklen_t);
    }
}

async fn announce(s: &UdpSocket, ifaces: &[Iface]) {
    let routes = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let last = *LAST_PHONE.lock().unwrap_or_else(|p| p.into_inner());
    for i in ifaces {
        let msg = super::qr_probe::sdp_announce("", &i.ip.to_string());
        multicast_from(s, i.ip);
        let _ = s.send_to(msg.as_bytes(), (GROUP, PORT)).await;
        // Phones ignore multicast while asleep: also write to the phone itself.
        let mut to: Vec<Ipv4Addr> = last.into_iter().filter(|p| p.octets()[..3] == i.ip.octets()[..3]).collect();
        if is_cable(&i.name) {
            to.extend(gateway(&routes, &i.name));
        }
        to.dedup();
        for ip in to {
            let _ = s.send_to(msg.as_bytes(), (ip, PORT)).await;
        }
    }
}

/// Runs for as long as the phone server does.
pub async fn run() {
    let s = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)).await {
        Ok(s) => s,
        Err(e) => return println!("  ! UDP {PORT}: {e}; the phone won't find this computer by itself"),
    };
    let _ = s.set_multicast_loop_v4(false);
    let mut known: Vec<Iface> = Vec::new();
    let mut eager_until = Instant::now() + EAGER;
    let mut last_sent: Option<Instant> = None;
    let (mut was_connected, mut missing) = (false, 0);
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut buf = [0u8; 2048];
    loop {
        tokio::select! {
            r = s.recv_from(&mut buf) => {
                let Ok((n, SocketAddr::V4(from))) = r else { continue };
                if !from.ip().is_private() || !is_query(&buf[..n]) || !super::qr_probe::has_paired_phone() {
                    continue;
                }
                // Our address as this phone sees it.
                let Some(me) = own_address_towards(*from.ip()) else { continue };
                if me == *from.ip() {
                    continue;
                }
                let reply = super::qr_probe::sdp_announce(&String::from_utf8_lossy(&buf[..n]), &me.to_string());
                if crate::util::debug() {
                    println!("  → SDP ANNOUNCE to {from}");
                }
                let _ = s.send_to(reply.as_bytes(), from).await;
            }
            _ = tick.tick() => {
                let now = interfaces();
                if now != known {
                    for i in now.iter().filter(|i| !known.contains(i)) {
                        // Already a member (same interface, new address): fine.
                        let _ = s.join_multicast_v4(GROUP, i.ip);
                        println!("network: {} on {} ({})", i.ip, i.name, if is_cable(&i.name) { "usb" } else { "not usb" });
                    }
                    known = now;
                    eager_until = Instant::now() + EAGER;
                }
                let connected = crate::events::connected();
                if connected {
                    was_connected = true;
                    // The cable was pulled or the Wi-Fi left: nothing can come
                    // through that address again, so don't wait minutes for
                    // the kernel to give up. Twice, in case DHCP is renewing.
                    let ours = *OUR_END.lock().unwrap_or_else(|p| p.into_inner());
                    let gone = ours.is_some_and(|o| !known.iter().any(|i| IpAddr::V4(i.ip) == o) && o.to_string().parse::<Ipv4Addr>().is_ok_and(|v| v.is_private()));
                    missing = if gone { missing + 1 } else { 0 };
                    if missing == 2 {
                        println!("our address {ours:?} is gone; closing the phone's old connection");
                        super::qr_probe::replace_data_channel();
                    }
                    continue;
                }
                missing = 0;
                if was_connected {
                    was_connected = false;
                    eager_until = Instant::now() + EAGER;
                }
                let due = Instant::now() < eager_until || last_sent.is_none_or(|t| t.elapsed() >= SLOW);
                if due && !known.is_empty() && super::qr_probe::has_paired_phone() {
                    last_sent = Some(Instant::now());
                    announce(&s, &known).await;
                }
            }
        }
    }
}

fn own_address_towards(peer: Ipv4Addr) -> Option<Ipv4Addr> {
    let s = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    s.connect((peer, 9)).ok()?; // no packet is sent for a UDP connect
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_gateway() {
        let t = "Iface\tDestination\tGateway\tFlags\n\
                 enp0s20f0u2\t0014A10A\t00000000\t0001\n\
                 enp0s20f0u2\t00000000\t4914A10A\t0003\n\
                 wlp0s20f3\t00000000\t0101A8C0\t0003\n";
        assert_eq!(gateway(t, "enp0s20f0u2"), Some(Ipv4Addr::new(10, 161, 20, 73)));
        assert_eq!(gateway(t, "wlp0s20f3"), Some(Ipv4Addr::new(192, 168, 1, 1)));
        assert_eq!(gateway(t, "eth0"), None);
    }

    #[test]
    fn recognises_queries_only() {
        assert!(is_query(b"QUERY * HTTP/1.1\r\nMAN: \"sdp/1\"\r\nNS: scp.device\r\n\r\n"));
        assert!(!is_query(b"ANNOUNCE * HTTP/1.1\r\nMAN: \"sdp/1\"\r\n\r\n"));
        // Ordinary SSDP uses the same group.
        assert!(!is_query(b"M-SEARCH * HTTP/1.1\r\nMAN: \"ssdp:discover\"\r\n\r\n"));
    }

    #[test]
    fn announce_names_us() {
        let m = super::super::qr_probe::sdp_announce("", "10.161.20.219");
        assert!(m.starts_with("ANNOUNCE * HTTP/1.1\r\nMAN: \"sdp/1\"\r\nNS: scp.device\r\n"));
        assert!(m.contains("\r\nVIRTUAL_IP: 10.161.20.219\r\n") && m.ends_with("\r\n\r\n"));
    }
}
