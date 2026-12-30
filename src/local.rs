use crate::monitor::{Adapter, Addresses, Kind, Link, Pair, Reach, Session, Signal, Status, now};
use pulse_ui::{Latest, egui::Context};
use std::{
    collections::HashMap,
    io,
    net::{Ipv4Addr, Ipv6Addr},
    ptr,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS, HANDLE},
        NetworkManagement::{IpHelper::*, Ndis, WiFi::*},
        Networking::{NetworkListManager::*, WinSock::*},
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        },
    },
    core::GUID,
};

pub struct Monitor {
    pub latest: Arc<Latest<Session>>,
    refresh: mpsc::SyncSender<()>,
}

impl Monitor {
    pub fn start(ctx: &Context) -> io::Result<Self> {
        let latest = Latest::new(ctx);
        let output = latest.clone();
        let (refresh, requests) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("Windows network status".into())
            .spawn(move || {
                let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                let mut manager = None;
                let mut cache = Cache::default();
                let mut session = Session::new(now(), Instant::now());
                let mut force = true;
                loop {
                    let status = if com { read_status(&mut manager) } else { None };
                    let adapters = cache.adapters(force);
                    session.observe(now(), Instant::now(), status, adapters);
                    // Accumulate history here, not in the UI: minimizing the window must not lose outages.
                    output.post(session.clone());
                    force = match requests.recv_timeout(Duration::from_secs(1)) {
                        Ok(()) => true,
                        Err(mpsc::RecvTimeoutError::Timeout) => false,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                }
                drop(manager);
                if com {
                    unsafe { CoUninitialize() };
                }
            })?;
        Ok(Self { latest, refresh })
    }

    pub fn refresh(&self) -> bool {
        !matches!(
            self.refresh.try_send(()),
            Err(mpsc::TrySendError::Disconnected(()))
        )
    }
}

fn read_status(manager: &mut Option<INetworkListManager>) -> Option<Status> {
    if manager.is_none() {
        *manager = unsafe { CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL) }.ok();
    }
    match unsafe { manager.as_ref()?.GetConnectivity() } {
        Ok(flags) => Some(decode(flags)),
        Err(_) => {
            *manager = None;
            None
        }
    }
}

fn decode(flags: NLM_CONNECTIVITY) -> Status {
    let family = |levels: [NLM_CONNECTIVITY; 4]| {
        [
            Reach::Internet,
            Reach::Local,
            Reach::Subnet,
            Reach::NoTraffic,
        ]
        .into_iter()
        .zip(levels)
        .find(|(_, mask)| flags.0 & mask.0 != 0)
        .map_or(Reach::Disconnected, |(reach, _)| reach)
    };
    Status {
        v4: family([
            NLM_CONNECTIVITY_IPV4_INTERNET,
            NLM_CONNECTIVITY_IPV4_LOCALNETWORK,
            NLM_CONNECTIVITY_IPV4_SUBNET,
            NLM_CONNECTIVITY_IPV4_NOTRAFFIC,
        ]),
        v6: family([
            NLM_CONNECTIVITY_IPV6_INTERNET,
            NLM_CONNECTIVITY_IPV6_LOCALNETWORK,
            NLM_CONNECTIVITY_IPV6_SUBNET,
            NLM_CONNECTIVITY_IPV6_NOTRAFFIC,
        ]),
    }
}

#[derive(Default)]
struct Cache {
    links: Vec<(u64, Link)>,
    configured: Option<Instant>,
    addresses: HashMap<u64, Addresses>,
    signals: HashMap<u64, Signal>,
    signal_time: Option<Instant>,
}

impl Cache {
    fn adapters(&mut self, force: bool) -> Option<Vec<Adapter>> {
        let mut rows = read_table()?;
        let links = rows.iter().map(|(a, _)| (a.id, a.link)).collect::<Vec<_>>();
        let changed = force || self.links != links;
        self.links = links;
        if changed
            || self
                .configured
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
        {
            self.addresses = read_addresses();
            self.configured = Some(Instant::now());
        }
        let signal_due = changed
            || self
                .signal_time
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
        if signal_due {
            self.signal_time = Some(Instant::now());
            self.signals
                .retain(|id, _| self.links.contains(&(*id, Link::Up)));
        }
        for (a, guid) in &mut rows {
            a.addresses = self.addresses.get(&a.id).cloned();
            if a.kind == Kind::Wifi && a.up() {
                // Do not keep asking after a privacy denial. F5 explicitly retries.
                if signal_due && (force || self.signals.get(&a.id) != Some(&Signal::Denied)) {
                    self.signals.insert(a.id, read_signal(guid));
                }
                a.signal = self
                    .signals
                    .get(&a.id)
                    .copied()
                    .unwrap_or(Signal::Unavailable);
            }
        }
        Some(rows.into_iter().map(|(a, _)| a).collect())
    }
}

fn read_table() -> Option<Vec<(Adapter, GUID)>> {
    let mut table = ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) } != ERROR_SUCCESS || table.is_null() {
        return None;
    }
    // The one-element trailing array in the binding actually holds NumEntries rows.
    let rows = unsafe {
        std::slice::from_raw_parts(
            ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        )
    };
    let adapters = rows
        .iter()
        .filter(|row| row.Type != IF_TYPE_SOFTWARE_LOOPBACK)
        .map(|row| (adapter(row), row.InterfaceGuid))
        .collect();
    unsafe { FreeMibTable(table.cast()) };
    Some(adapters)
}

fn adapter(row: &MIB_IF_ROW2) -> Adapter {
    let text = |value: &[u16]| {
        let end = value.iter().position(|&c| c == 0).unwrap_or(value.len());
        String::from_utf16_lossy(&value[..end]).replace(char::is_control, "")
    };
    let link = if row.AdminStatus == Ndis::NET_IF_ADMIN_STATUS_DOWN {
        Link::Disabled
    } else {
        match row.OperStatus {
            Ndis::IfOperStatusUp => Link::Up,
            Ndis::IfOperStatusDown => Link::Down,
            Ndis::IfOperStatusTesting => Link::Testing,
            Ndis::IfOperStatusDormant => Link::Dormant,
            Ndis::IfOperStatusNotPresent => Link::Absent,
            Ndis::IfOperStatusLowerLayerDown => Link::LowerDown,
            _ => Link::Unknown,
        }
    };
    // Some radio drivers expose an Ethernet-compatible interface over a wireless medium.
    let kind = match (row.Type, row.PhysicalMediumType) {
        (IF_TYPE_TUNNEL, _) => Kind::Tunnel,
        (IF_TYPE_PPP, _) => Kind::Ppp,
        (IF_TYPE_IEEE80211, _)
        | (_, Ndis::NdisPhysicalMediumNative802_11 | Ndis::NdisPhysicalMediumWirelessLan) => {
            Kind::Wifi
        }
        (IF_TYPE_WWANPP | IF_TYPE_WWANPP2, _) | (_, Ndis::NdisPhysicalMediumWirelessWan) => {
            Kind::Cellular
        }
        (_, Ndis::NdisPhysicalMediumBluetooth) => Kind::Bluetooth,
        (IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE8023AD_LAG, _)
        | (_, Ndis::NdisPhysicalMedium802_3) => Kind::Ethernet,
        _ => Kind::Other,
    };
    let mut name = text(&row.Alias);
    if name.trim().is_empty() {
        name = format!("{} #{}", kind.label(), row.InterfaceIndex);
    }
    Adapter {
        id: unsafe { row.InterfaceLuid.Value },
        name,
        description: text(&row.Description),
        kind,
        // HardwareInterface is the low bit of InterfaceAndOperStatusFlags.
        hardware: row.InterfaceAndOperStatusFlags._bitfield & 1 != 0,
        link,
        speed: Pair {
            rx: row.ReceiveLinkSpeed,
            tx: row.TransmitLinkSpeed,
        },
        bytes: Pair {
            rx: row.InOctets,
            tx: row.OutOctets,
        },
        errors: Pair {
            rx: row.InErrors,
            tx: row.OutErrors,
        },
        discards: Pair {
            rx: row.InDiscards,
            tx: row.OutDiscards,
        },
        mtu: row.Mtu,
        signal: Signal::NotConnected,
        addresses: None,
    }
}

fn read_addresses() -> HashMap<u64, Addresses> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_INCLUDE_ALL_INTERFACES
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_FRIENDLY_NAME;
    let mut bytes = 15 * 1024;
    let mut result = HashMap::new();
    for _ in 0..3 {
        if bytes == 0 || bytes > 16 * 1024 * 1024 {
            break;
        }
        // The API fills one aligned, caller-owned buffer with linked lists and socket addresses.
        let count = (bytes as usize).div_ceil(size_of::<IP_ADAPTER_ADDRESSES_LH>());
        let mut buffer = vec![IP_ADAPTER_ADDRESSES_LH::default(); count];
        let head = buffer.as_mut_ptr();
        let code = unsafe {
            GetAdaptersAddresses(AF_UNSPEC.0.into(), flags, None, Some(head), &mut bytes)
        };
        if code == ERROR_BUFFER_OVERFLOW.0 {
            continue;
        }
        if code == ERROR_SUCCESS.0 {
            let mut node = head;
            unsafe {
                while let Some(record) = node.as_ref() {
                    result.insert(record.Luid.Value, addresses(record));
                    node = record.Next;
                }
            }
        }
        break;
    }
    result
}

// All pointers belong to the successful GetAdaptersAddresses call and are used before its buffer drops.
unsafe fn addresses(record: &IP_ADAPTER_ADDRESSES_LH) -> Addresses {
    let mut result = Addresses::default();
    unsafe {
        let mut local = record.FirstUnicastAddress;
        while let Some(entry) = local.as_ref() {
            if let Some(ip) = ip_text(entry.Address) {
                result
                    .local
                    .push(format!("{ip}/{}", entry.OnLinkPrefixLength));
            }
            local = entry.Next;
        }
        let mut gateway = record.FirstGatewayAddress;
        while let Some(entry) = gateway.as_ref() {
            if let Some(ip) = ip_text(entry.Address) {
                result.gateways.push(ip);
            }
            gateway = entry.Next;
        }
        let mut dns = record.FirstDnsServerAddress;
        while let Some(entry) = dns.as_ref() {
            if let Some(ip) = ip_text(entry.Address) {
                result.dns.push(ip);
            }
            dns = entry.Next;
        }
    }
    result
}

unsafe fn ip_text(address: SOCKET_ADDRESS) -> Option<String> {
    let p = address.lpSockaddr;
    let size = usize::try_from(address.iSockaddrLength).ok()?;
    if p.is_null() || size < size_of::<SOCKADDR>() {
        return None;
    }
    unsafe {
        match (*p).sa_family {
            AF_INET if size >= size_of::<SOCKADDR_IN>() => {
                let raw = (*p.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr;
                Some(Ipv4Addr::from(raw.to_ne_bytes()).to_string())
            }
            AF_INET6 if size >= size_of::<SOCKADDR_IN6>() => {
                let addr = &*p.cast::<SOCKADDR_IN6>();
                let value = Ipv6Addr::from(addr.sin6_addr.u.Byte);
                let scope = addr.Anonymous.sin6_scope_id;
                Some(if scope == 0 {
                    value.to_string()
                } else {
                    format!("{value}%{scope}")
                })
            }
            _ => None,
        }
    }
}

fn read_signal(guid: &GUID) -> Signal {
    let mut handle = HANDLE::default();
    let mut version = 0;
    let open = unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) };
    if open != ERROR_SUCCESS.0 {
        return signal_error(open);
    }
    let mut size = 0;
    let mut data = ptr::null_mut();
    // Query just the current link's LONG RSSI, never connection profiles or nearby networks.
    unsafe {
        let code = WlanQueryInterface(
            handle,
            guid,
            wlan_intf_opcode_rssi,
            None,
            &mut size,
            &mut data,
            None,
        );
        let _ = WlanCloseHandle(handle, None);
        if code != ERROR_SUCCESS.0 || data.is_null() {
            return signal_error(code);
        }
        let value =
            (size as usize >= size_of::<i32>()).then(|| data.cast::<i32>().read_unaligned());
        WlanFreeMemory(data);
        match value {
            Some(dbm @ -127..=-1) => Signal::Dbm(dbm),
            _ => Signal::Unavailable,
        }
    }
}

fn signal_error(code: u32) -> Signal {
    if code == ERROR_ACCESS_DENIED.0 {
        Signal::Denied
    } else {
        Signal::Unavailable
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_status_uses_the_best_level_per_protocol() {
        let state = decode(NLM_CONNECTIVITY(
            NLM_CONNECTIVITY_IPV4_LOCALNETWORK.0
                | NLM_CONNECTIVITY_IPV4_SUBNET.0
                | NLM_CONNECTIVITY_IPV6_INTERNET.0
                | NLM_CONNECTIVITY_IPV6_NOTRAFFIC.0,
        ));
        assert_eq!(state.v4, Reach::Local);
        assert_eq!(state.v6, Reach::Internet);
        assert_eq!(state.overall(), Reach::Internet);
        assert_eq!(
            decode(NLM_CONNECTIVITY_IPV4_NOTRAFFIC).overall(),
            Reach::NoTraffic
        );
        assert_eq!(
            decode(NLM_CONNECTIVITY_DISCONNECTED).overall(),
            Reach::Disconnected
        );
    }

    #[test]
    fn adapter_fields_are_directional_and_admin_down_takes_precedence() {
        let mut row = MIB_IF_ROW2 {
            Type: IF_TYPE_IEEE80211,
            InOctets: 9_000,
            OutOctets: 300,
            ReceiveLinkSpeed: 30_000_000,
            TransmitLinkSpeed: 5_000_000,
            OperStatus: Ndis::IfOperStatusUp,
            InterfaceAndOperStatusFlags: MIB_IF_ROW2_0 { _bitfield: 1 },
            ..Default::default()
        };
        row.Alias[..6].copy_from_slice(&[65, 10, 66, 0, 67, 0]);
        let wifi = adapter(&row);
        assert_eq!(
            (wifi.kind, wifi.link, wifi.name.as_str()),
            (Kind::Wifi, Link::Up, "AB")
        );
        assert!(wifi.hardware);
        assert_eq!(wifi.bytes, Pair { rx: 9000, tx: 300 });
        assert_eq!(
            wifi.speed,
            Pair {
                rx: 30_000_000,
                tx: 5_000_000
            }
        );
        row.Type = IF_TYPE_ETHERNET_CSMACD;
        row.PhysicalMediumType = Ndis::NdisPhysicalMediumWirelessLan;
        assert_eq!(adapter(&row).kind, Kind::Wifi);
        row.PhysicalMediumType = Ndis::NdisPhysicalMedium802_3;
        row.AdminStatus = Ndis::NET_IF_ADMIN_STATUS_DOWN;
        row.InterfaceAndOperStatusFlags._bitfield = 0;
        let ethernet = adapter(&row);
        assert_eq!(
            (ethernet.kind, ethernet.link),
            (Kind::Ethernet, Link::Disabled)
        );
        assert!(!ethernet.hardware);
    }

    #[test]
    fn ip_helper_preserves_network_byte_order_prefix_and_scope_and_ignores_short_addresses() {
        let mut v4 = SOCKADDR_IN {
            sin_family: AF_INET,
            ..Default::default()
        };
        v4.sin_addr.S_un.S_addr = u32::from_ne_bytes([192, 0, 2, 9]);
        let mut v6 = SOCKADDR_IN6 {
            sin6_family: AF_INET6,
            ..Default::default()
        };
        v6.sin6_addr.u.Byte = "2001:db8::2".parse::<Ipv6Addr>().unwrap().octets();
        v6.Anonymous.sin6_scope_id = 7;
        let mut unicast = IP_ADAPTER_UNICAST_ADDRESS_LH {
            Address: SOCKET_ADDRESS {
                lpSockaddr: (&raw mut v4).cast(),
                iSockaddrLength: size_of::<SOCKADDR_IN>() as i32,
            },
            OnLinkPrefixLength: 24,
            ..Default::default()
        };
        let mut gateway = IP_ADAPTER_GATEWAY_ADDRESS_LH {
            Address: SOCKET_ADDRESS {
                lpSockaddr: (&raw mut v6).cast(),
                iSockaddrLength: size_of::<SOCKADDR_IN6>() as i32,
            },
            ..Default::default()
        };
        let mut dns = IP_ADAPTER_DNS_SERVER_ADDRESS_XP {
            Address: SOCKET_ADDRESS {
                iSockaddrLength: 4,
                ..gateway.Address
            },
            ..Default::default()
        };
        let config = IP_ADAPTER_ADDRESSES_LH {
            FirstUnicastAddress: &raw mut unicast,
            FirstGatewayAddress: &raw mut gateway,
            FirstDnsServerAddress: &raw mut dns,
            ..Default::default()
        };
        let parsed = unsafe { addresses(&config) };
        assert_eq!(parsed.local, ["192.0.2.9/24"]);
        assert_eq!(parsed.gateways, ["2001:db8::2%7"]);
        assert!(parsed.dns.is_empty());
    }
}
