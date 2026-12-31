//! On-demand IP Helper and NLM snapshots. No sockets are opened by the sampler.
use super::monitor::{Adapter, Addresses, Kind, Link, Pair, Reach, Signal, Status};
use std::{
    collections::HashMap,
    net::{Ipv4Addr, Ipv6Addr},
    ptr,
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

pub fn connectivity() -> Option<Status> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let result =
            CoCreateInstance::<_, INetworkListManager>(&NetworkListManager, None, CLSCTX_ALL)
                .and_then(|manager| manager.GetConnectivity());
        CoUninitialize();
        result.ok().map(decode)
    }
}

fn decode(flags: NLM_CONNECTIVITY) -> Status {
    let best = |levels: [NLM_CONNECTIVITY; 4]| {
        [
            Reach::Internet,
            Reach::Local,
            Reach::Subnet,
            Reach::NoTraffic,
        ]
        .into_iter()
        .zip(levels)
        .find(|(_, level)| flags.0 & level.0 != 0)
        .map_or(Reach::Disconnected, |(reach, _)| reach)
    };
    Status {
        v4: best([
            NLM_CONNECTIVITY_IPV4_INTERNET,
            NLM_CONNECTIVITY_IPV4_LOCALNETWORK,
            NLM_CONNECTIVITY_IPV4_SUBNET,
            NLM_CONNECTIVITY_IPV4_NOTRAFFIC,
        ]),
        v6: best([
            NLM_CONNECTIVITY_IPV6_INTERNET,
            NLM_CONNECTIVITY_IPV6_LOCALNETWORK,
            NLM_CONNECTIVITY_IPV6_SUBNET,
            NLM_CONNECTIVITY_IPV6_NOTRAFFIC,
        ]),
    }
}

#[derive(Default)]
pub struct Sampler {
    links: Vec<(u64, Link)>,
    last_config: Option<Instant>,
    config: HashMap<u64, Addresses>,
    signals: HashMap<u64, Signal>,
    last_signal: Option<Instant>,
}

impl Sampler {
    pub fn read(&mut self, force: bool) -> Option<Vec<Adapter>> {
        let mut table = ptr::null_mut();
        if unsafe { GetIfTable2(&mut table) } != ERROR_SUCCESS || table.is_null() {
            return None;
        }
        // IP Helper owns the trailing array of NumEntries rows, not just the first row.
        let rows = unsafe {
            std::slice::from_raw_parts(
                ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>(),
                (*table).NumEntries as usize,
            )
        };
        let mut entries: Vec<_> = rows
            .iter()
            .filter(|row| row.Type != IF_TYPE_SOFTWARE_LOOPBACK)
            .map(|row| (adapter(row), row.InterfaceGuid))
            .collect();
        unsafe { FreeMibTable(table.cast()) };

        let links = entries
            .iter()
            .map(|(a, _)| (a.id, a.link))
            .collect::<Vec<_>>();
        let changed = force || links != self.links;
        self.links = links;
        if changed
            || self
                .last_config
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(10))
        {
            self.config = ip_configuration();
            self.last_config = Some(Instant::now());
        }
        let read_signal = changed
            || self
                .last_signal
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
        if read_signal {
            self.last_signal = Some(Instant::now());
            self.signals
                .retain(|id, _| self.links.contains(&(*id, Link::Up)));
        }
        for (a, guid) in &mut entries {
            a.addresses = self.config.get(&a.id).cloned();
            if a.kind == Kind::Wifi && a.up() {
                if read_signal && (force || self.signals.get(&a.id) != Some(&Signal::Denied)) {
                    self.signals.insert(a.id, rssi(guid));
                }
                a.signal = self
                    .signals
                    .get(&a.id)
                    .copied()
                    .unwrap_or(Signal::Unavailable);
            }
        }
        Some(entries.into_iter().map(|(a, _)| a).collect())
    }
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
    let name = text(&row.Alias);
    Adapter {
        id: unsafe { row.InterfaceLuid.Value },
        name: if name.trim().is_empty() {
            format!("{} #{}", kind.label(), row.InterfaceIndex)
        } else {
            name
        },
        description: text(&row.Description),
        kind,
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

fn ip_configuration() -> HashMap<u64, Addresses> {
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
        let count = (bytes as usize).div_ceil(size_of::<IP_ADAPTER_ADDRESSES_LH>());
        let mut buffer = vec![IP_ADAPTER_ADDRESSES_LH::default(); count];
        let mut node = buffer.as_mut_ptr();
        let code = unsafe {
            GetAdaptersAddresses(AF_UNSPEC.0.into(), flags, None, Some(node), &mut bytes)
        };
        if code == ERROR_BUFFER_OVERFLOW.0 {
            continue;
        }
        if code == ERROR_SUCCESS.0 {
            // All linked lists and socket addresses belong to this aligned buffer.
            unsafe {
                while let Some(record) = node.as_ref() {
                    let mut addresses = Addresses::default();
                    let mut local = record.FirstUnicastAddress;
                    while let Some(entry) = local.as_ref() {
                        if let Some(ip) = address(entry.Address) {
                            addresses
                                .local
                                .push(format!("{ip}/{}", entry.OnLinkPrefixLength));
                        }
                        local = entry.Next;
                    }
                    let mut gateway = record.FirstGatewayAddress;
                    while let Some(entry) = gateway.as_ref() {
                        addresses.gateways.extend(address(entry.Address));
                        gateway = entry.Next;
                    }
                    let mut dns = record.FirstDnsServerAddress;
                    while let Some(entry) = dns.as_ref() {
                        addresses.dns.extend(address(entry.Address));
                        dns = entry.Next;
                    }
                    result.insert(record.Luid.Value, addresses);
                    node = record.Next;
                }
            }
        }
        break;
    }
    result
}

unsafe fn address(socket: SOCKET_ADDRESS) -> Option<String> {
    let p = socket.lpSockaddr;
    let size = usize::try_from(socket.iSockaddrLength).ok()?;
    if p.is_null() || size < size_of::<SOCKADDR>() {
        return None;
    }
    unsafe {
        match (*p).sa_family {
            AF_INET if size >= size_of::<SOCKADDR_IN>() => {
                let value = (*p.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr;
                Some(Ipv4Addr::from(value.to_ne_bytes()).to_string())
            }
            AF_INET6 if size >= size_of::<SOCKADDR_IN6>() => {
                let raw = &*p.cast::<SOCKADDR_IN6>();
                let ip = Ipv6Addr::from(raw.sin6_addr.u.Byte);
                let scope = raw.Anonymous.sin6_scope_id;
                Some(if scope == 0 {
                    ip.to_string()
                } else {
                    format!("{ip}%{scope}")
                })
            }
            _ => None,
        }
    }
}

fn rssi(guid: &GUID) -> Signal {
    let error = |code| {
        if code == ERROR_ACCESS_DENIED.0 {
            Signal::Denied
        } else {
            Signal::Unavailable
        }
    };
    let mut handle = HANDLE::default();
    let mut version = 0;
    let mut size = 0;
    let mut data = ptr::null_mut();
    // Read only the connected interface's signal strength, never nearby networks.
    unsafe {
        let open = WlanOpenHandle(2, None, &mut version, &mut handle);
        if open != ERROR_SUCCESS.0 {
            return error(open);
        }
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
            return error(code);
        }
        let dbm = (size as usize >= size_of::<i32>()).then(|| data.cast::<i32>().read_unaligned());
        WlanFreeMemory(data);
        match dbm {
            Some(value @ -127..=-1) => Signal::Dbm(value),
            _ => Signal::Unavailable,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_protocol_uses_its_best_windows_flag() {
        let status = decode(NLM_CONNECTIVITY(
            NLM_CONNECTIVITY_IPV4_LOCALNETWORK.0
                | NLM_CONNECTIVITY_IPV4_NOTRAFFIC.0
                | NLM_CONNECTIVITY_IPV6_INTERNET.0,
        ));
        assert_eq!(status.v4, Reach::Local);
        assert_eq!(status.v6, Reach::Internet);
        assert_eq!(
            decode(NLM_CONNECTIVITY_DISCONNECTED).overall(),
            Reach::Disconnected
        );
    }
}
