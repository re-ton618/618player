//! Finding devices on the same network, and being found: mDNS, as printers
//! do, under a name of this app's own. What is told of this device is what
//! it calls itself, its key and where it answers, on each network it is on
//! and only while it is looked for: a [`Search`] that is dropped takes it
//! back.
//!
//! Anyone on the network may answer, with anything. An answer only says
//! where to dial: who answers there proves its key itself, and only an
//! address of a network this device is on is dialed at all.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use if_addrs::IfAddr;
use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use tokio::sync::mpsc::Sender;
use tokio::task::JoinHandle;

use super::link::Met;
use super::{note, DeviceId, MOST_NAME};
use crate::names;

/// What this app's devices are looked for under.
const SERVICE: &str = "_618player-sync._udp.local.";
/// What a device is called by itself is told under.
const NAME: &str = "name";
/// How long, in seconds, what is told holds without being told again: a
/// device that went without a word is gone from the list after it.
const HOLDS: u32 = 30;
/// The addresses of one device that are dialed, at most.
const MOST_ADDRESSES: usize = 8;

/// A device as it was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    pub(super) id: DeviceId,
    pub(super) name: String,
    pub(super) at: Vec<SocketAddr>,
}

/// What a search tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Seen {
    Here(Found),
    Gone(DeviceId),
    /// It ended by itself, and is to be begun again.
    Ended,
}

/// Looks for devices, and has this one found, until it is dropped.
pub(super) struct Search {
    daemon: ServiceDaemon,
    listens: JoinHandle<()>,
    /// The port this device is told to answer on.
    pub(super) port: u16,
    #[cfg(target_os = "android")]
    _lock: Option<crate::platform::android::multicast::MulticastLock>,
}

impl Search {
    /// Tells of the device `me`, called `name`, which answers on `port`,
    /// and passes on those that are found.
    pub(super) fn start(
        me: DeviceId,
        name: &str,
        port: u16,
        met: Sender<Met>,
    ) -> Result<Self, mdns_sd::Error> {
        #[cfg(test)]
        assert!(is_alone(), "a test tells of itself on a real network");
        #[cfg(target_os = "android")]
        let lock = crate::platform::android::multicast::MulticastLock::hold()
            .inspect_err(|error| note(format_args!("no multicast lock: {error}")))
            .ok();
        let daemon = ServiceDaemon::new()?;
        // The line is IPv4 alone, and this computer is no other device.
        daemon.disable_interface(vec![IfKind::IPv6, IfKind::LoopbackV4])?;
        let label = me.to_string();
        let mut told = ServiceInfo::new(
            SERVICE,
            &label,
            &format!("{label}.local."),
            "",
            port,
            &[(NAME, name)][..],
        )?
        .enable_addr_auto();
        // The label is this device's key: it is nobody else's.
        told.set_requires_probe(false);
        told.set_host_ttl(HOLDS)?;
        told.set_other_ttl(HOLDS)?;
        let found = daemon.browse(SERVICE)?;
        daemon.register(told)?;
        let listens = tokio::spawn(async move {
            while let Ok(event) = found.recv_async().await {
                let seen = match event {
                    ServiceEvent::ServiceResolved(told) => {
                        let Some(id) = id_of(told.get_fullname()).filter(|id| *id != me) else {
                            continue;
                        };
                        let port = told.get_port();
                        let at = told.get_addresses_v4();
                        let mut at: Vec<SocketAddr> = at
                            .into_iter()
                            .filter(|at| is_near(IpAddr::V4(*at)))
                            .map(|at| SocketAddr::from((at, port)))
                            .collect();
                        at.sort_unstable();
                        at.truncate(MOST_ADDRESSES);
                        let name = told.get_property_val_str(NAME).unwrap_or_default();
                        Seen::Here(Found {
                            id,
                            name: names::called(name, MOST_NAME),
                            at,
                        })
                    }
                    ServiceEvent::ServiceRemoved(_, name) => match id_of(&name) {
                        Some(id) => Seen::Gone(id),
                        None => continue,
                    },
                    _ => continue,
                };
                if met.send(Met::Seen(seen)).await.is_err() {
                    return;
                }
            }
            let _ = met.send(Met::Seen(Seen::Ended)).await;
        });
        Ok(Self {
            daemon,
            listens,
            port,
            #[cfg(target_os = "android")]
            _lock: lock,
        })
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.listens.abort();
        // Its thread says goodbye for this device before it ends.
        if let Err(error) = self.daemon.shutdown() {
            note(format_args!("the search did not end: {error}"));
        }
    }
}

/// The device that is told of under this full name.
fn id_of(name: &str) -> Option<DeviceId> {
    let label = name.strip_suffix(SERVICE)?.strip_suffix('.')?;
    DeviceId::read(&label.to_ascii_lowercase())
}

/// Where this device answers that is bound to `bound`: on each network it is
/// on, unless that is one address already.
pub(super) fn own_addresses(bound: SocketAddr) -> Vec<SocketAddr> {
    if !bound.ip().is_unspecified() {
        return vec![bound];
    }
    let all = if_addrs::get_if_addrs().unwrap_or_default();
    all.iter()
        .filter(|own| !own.is_loopback() && own.ip().is_ipv4())
        .map(|own| SocketAddr::new(own.ip(), bound.port()))
        .collect()
}

/// The networks this device is on, as they are now: each by an address of
/// this device's and its netmask.
pub(super) struct Networks(Vec<(Ipv4Addr, Ipv4Addr)>);

impl Networks {
    /// None where the system does not tell.
    pub(super) fn now() -> Option<Self> {
        let all = if_addrs::get_if_addrs().ok()?;
        let own = all.iter().filter_map(|own| match &own.addr {
            IfAddr::V4(own) => Some((own.ip, own.netmask)),
            IfAddr::V6(_) => None,
        });
        Some(Self(own.collect()))
    }

    #[cfg(test)]
    pub(super) fn of(own: &[(&str, &str)]) -> Self {
        Self(own.iter().map(|(ip, netmask)| (ip.parse().unwrap(), netmask.parse().unwrap())).collect())
    }

    /// Whether `ip` is an address of one of them, or of this computer
    /// itself: neither is anything else dialed, nor is anyone let in from
    /// elsewhere, nor is a line kept that goes there.
    pub(super) fn have(&self, ip: IpAddr) -> bool {
        let IpAddr::V4(ip) = ip.to_canonical() else {
            return false;
        };
        ip.is_loopback() || self.0.iter().any(|(own, netmask)| is_within(ip, *own, *netmask))
    }
}

/// How far off an address is, the nearest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reach {
    /// On a network this device is on ([`Networks::have`]).
    Near,
    /// On another that is nobody's but its owner's, as a VPN is.
    Private,
    Public,
}

impl Reach {
    pub(super) fn of(ip: IpAddr, networks: &Networks) -> Self {
        if networks.have(ip) {
            Self::Near
        } else if is_private(ip) {
            Self::Private
        } else {
            Self::Public
        }
    }
}

/// Whether nothing on the internet has the address `ip`.
fn is_private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            // What carriers, and VPNs such as Tailscale, give out (RFC 6598).
            let is_shared = ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64;
            ip.is_private() || ip.is_link_local() || is_shared
        }
        IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

/// Whether `ip` is an address of a network this device is on now
/// ([`Networks::have`]).
pub(super) fn is_near(ip: IpAddr) -> bool {
    Networks::now().is_some_and(|networks| networks.have(ip))
}

/// Whether `ip` is an address of the network `own` is on.
fn is_within(ip: Ipv4Addr, own: Ipv4Addr, netmask: Ipv4Addr) -> bool {
    let netmask = netmask.to_bits();
    netmask != 0 && ip.to_bits() & netmask == own.to_bits() & netmask
}

/// Whether this process has a network of its own, made for a test: nothing
/// of it reaches the one this computer is on.
#[cfg(test)]
pub(super) fn is_alone() -> bool {
    if_addrs::get_if_addrs()
        .is_ok_and(|all| all.iter().all(|own| own.is_loopback() || own.name.starts_with("sync618")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_address_of_a_network_this_device_is_on_is_near() {
        let within = |ip: [u8; 4], own: [u8; 4], netmask: [u8; 4]| {
            is_within(ip.into(), own.into(), netmask.into())
        };
        assert!(within([192, 168, 1, 9], [192, 168, 1, 2], [255, 255, 255, 0]));
        assert!(!within([192, 168, 2, 9], [192, 168, 1, 2], [255, 255, 255, 0]));
        assert!(within([10, 9, 8, 7], [10, 1, 2, 3], [255, 0, 0, 0]));
        // The far end of a tunnel is not on this network, nor is everything
        // when an interface does not say.
        assert!(!within([10, 0, 0, 1], [10, 0, 0, 2], [255, 255, 255, 255]));
        assert!(!within([1, 1, 1, 1], [10, 0, 0, 2], [0, 0, 0, 0]));

        assert!(is_near([127, 0, 0, 1].into()));
        assert!(is_near("::ffff:127.0.0.1".parse().unwrap()));
        assert!(!is_near([1, 1, 1, 1].into()));
        assert!(!is_near("2001:db8::1".parse().unwrap()));
    }

    #[test]
    fn an_address_is_near_or_private_or_anywhere() {
        let networks = Networks::of(&[("192.168.1.7", "255.255.255.0"), ("8.8.4.4", "255.255.255.0")]);
        let reach = |ip: &str| Reach::of(ip.parse().unwrap(), &networks);
        for ip in ["192.168.1.20", "::ffff:192.168.1.20", "8.8.4.9"] {
            assert_eq!(reach(ip), Reach::Near, "{ip}");
        }
        for ip in [
            "10.1.2.3", "172.16.0.1", "172.31.255.1", "192.168.2.1", "169.254.3.4", "100.64.0.9",
            "100.127.255.1", "::ffff:100.64.0.9", "fd7a:115c:a1e0::1", "fe80::1",
        ] {
            assert_eq!(reach(ip), Reach::Private, "{ip}");
        }
        for ip in ["8.8.8.8", "172.32.0.1", "100.63.0.1", "100.128.0.1", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert_eq!(reach(ip), Reach::Public, "{ip}");
        }
        assert!(Reach::Near < Reach::Private && Reach::Private < Reach::Public);
    }

    #[test]
    fn a_device_is_told_of_by_its_key() {
        let id: DeviceId = iroh::SecretKey::from_bytes(&[7; 32]).public().into();
        // A label of a DNS name is 63 bytes at most.
        assert!(id.to_string().len() <= 63);
        assert_eq!(id_of(&format!("{id}.{SERVICE}")), Some(id));
        assert_eq!(id_of(&format!("{id}.{SERVICE}").to_uppercase().replace(&SERVICE.to_uppercase(), SERVICE)), Some(id));
        for name in ["", SERVICE, "phone._618player-sync._udp.local.", "a._other._udp.local."] {
            assert_eq!(id_of(name), None, "{name}");
        }
    }
}
