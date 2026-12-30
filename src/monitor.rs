use chrono::{DateTime, FixedOffset, Local};
use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

pub type Stamp = DateTime<FixedOffset>;
pub const WINDOW: Duration = Duration::from_secs(120);
pub const GAP: Duration = Duration::from_secs(5);
pub const OUTAGE_LIMIT: usize = 64;

pub fn now() -> Stamp {
    Local::now().fixed_offset()
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Reach {
    Disconnected,
    NoTraffic,
    Subnet,
    Local,
    Internet,
}

impl Reach {
    pub fn label(self) -> &'static str {
        match self {
            Self::Disconnected => "Disconnected",
            Self::NoTraffic => "No traffic",
            Self::Subnet => "Subnet only",
            Self::Local => "Local network",
            Self::Internet => "Internet",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Status {
    pub v4: Reach,
    pub v6: Reach,
}

impl Status {
    pub fn overall(self) -> Reach {
        self.v4.max(self.v6)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Ethernet,
    Wifi,
    Bluetooth,
    Cellular,
    Tunnel,
    Ppp,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ethernet => "Ethernet",
            Self::Wifi => "Wi-Fi",
            Self::Bluetooth => "Bluetooth",
            Self::Cellular => "Cellular",
            Self::Tunnel => "Tunnel",
            Self::Ppp => "PPP",
            Self::Other => "Other",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Link {
    Up,
    Disabled,
    Down,
    Dormant,
    Testing,
    Absent,
    LowerDown,
    Unknown,
}

impl Link {
    pub fn label(self) -> &'static str {
        match self {
            Self::Up => "Connected",
            Self::Disabled => "Disabled",
            Self::Down => "Disconnected",
            Self::Dormant => "Dormant",
            Self::Testing => "Testing",
            Self::Absent => "Not present",
            Self::LowerDown => "Lower link down",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Signal {
    Dbm(i32),
    Denied,
    Unavailable,
    NotConnected,
}

impl Signal {
    pub fn label(self) -> String {
        match self {
            Self::Dbm(value) => {
                let quality = match value {
                    -55.. => "Strong",
                    -67.. => "Good",
                    -74.. => "Fair",
                    _ => "Weak",
                };
                format!("{value} dBm · {quality}")
            }
            Self::Denied => "Access restricted".into(),
            Self::Unavailable => "Not reported".into(),
            Self::NotConnected => "Not connected".into(),
        }
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct Addresses {
    pub local: Vec<String>,
    pub gateways: Vec<String>,
    pub dns: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Pair {
    pub rx: u64,
    pub tx: u64,
}

impl Pair {
    pub fn link(self) -> String {
        let format_link = |speed| match speed {
            0 | u64::MAX => "Unknown".to_owned(),
            _ => bits(speed),
        };
        format!("{}  /  {}", format_link(self.rx), format_link(self.tx))
    }
}

#[derive(Clone)]
pub struct Adapter {
    pub id: u64,
    pub name: String,
    pub description: String,
    pub kind: Kind,
    pub hardware: bool,
    pub link: Link,
    pub speed: Pair,
    pub bytes: Pair,
    pub errors: Pair,
    pub discards: Pair,
    pub mtu: u32,
    pub signal: Signal,
    pub addresses: Option<Addresses>,
}

impl Adapter {
    pub fn up(&self) -> bool {
        self.link == Link::Up
    }

    pub fn medium(&self) -> String {
        if self.hardware {
            self.kind.label().into()
        } else {
            format!("{} · virtual", self.kind.label())
        }
    }

    fn priority(&self) -> (bool, bool, bool, &str) {
        let gateway = self
            .addresses
            .as_ref()
            .is_some_and(|a| !a.gateways.is_empty());
        (!self.up(), !gateway, !self.hardware, &self.name)
    }
}

#[derive(Clone)]
pub struct Point {
    pub at: Instant,
    pub stamp: Stamp,
    pub rate: Option<Pair>,
}

#[derive(Clone)]
pub struct Track {
    pub adapter: Adapter,
    pub points: VecDeque<Point>,
}

impl Track {
    pub fn rate(&self) -> Option<Pair> {
        self.points.back()?.rate
    }

    fn update(previous: Option<Self>, adapter: Adapter, at: Instant, stamp: Stamp) -> Self {
        let mut points = VecDeque::new();
        let mut rate = None;
        if let Some(old) = previous {
            points = old.points;
            if old.adapter.up()
                && adapter.up()
                && let Some(last) = points.back()
            {
                let elapsed = at.saturating_duration_since(last.at);
                rate = transfer_rate(old.adapter.bytes, adapter.bytes, elapsed);
            }
        }
        // Keep an explicit break across disconnects, driver resets and sleep.
        points.push_back(Point { at, stamp, rate });
        while points.len() > 360
            || points
                .front()
                .is_some_and(|p| at.saturating_duration_since(p.at) > WINDOW)
        {
            points.pop_front();
        }
        Self { adapter, points }
    }
}

fn transfer_rate(previous: Pair, current: Pair, elapsed: Duration) -> Option<Pair> {
    if elapsed.is_zero() || elapsed > GAP {
        return None;
    }
    let per_second = |delta: u64| (delta as f64 / elapsed.as_secs_f64()).round() as u64;
    Some(Pair {
        rx: per_second(current.rx.checked_sub(previous.rx)?),
        tx: per_second(current.tx.checked_sub(previous.tx)?),
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum End {
    Ongoing,
    Recovered(Stamp),
    Interrupted(Stamp),
}

impl End {
    pub fn label(self) -> String {
        match self {
            Self::Ongoing => "Ongoing".into(),
            Self::Recovered(t) => format!("Recovered {}", t.format("%H:%M:%S")),
            Self::Interrupted(t) => format!("Last seen {}", t.format("%H:%M:%S")),
        }
    }
}

#[derive(Clone)]
pub struct Outage {
    pub start: Stamp,
    pub initial: Reach,
    pub duration: Duration,
    pub end: End,
}

#[derive(Clone)]
pub struct Session {
    pub since: Stamp,
    pub stable_since: Stamp,
    pub stamp: Stamp,
    pub sampled: Instant,
    pub status: Option<Status>,
    pub tracks: Option<Vec<Track>>,
    pub outages: VecDeque<Outage>,
}

impl Session {
    pub fn new(stamp: Stamp, sampled: Instant) -> Self {
        Self {
            since: stamp,
            stable_since: stamp,
            stamp,
            sampled,
            status: None,
            tracks: None,
            outages: VecDeque::new(),
        }
    }

    pub fn observe(
        &mut self,
        stamp: Stamp,
        at: Instant,
        status: Option<Status>,
        adapters: Option<Vec<Adapter>>,
    ) {
        let elapsed = at.saturating_duration_since(self.sampled);
        let reach = status.map(Status::overall);
        if let Some(open) = self.outages.back_mut().filter(|o| o.end == End::Ongoing) {
            if elapsed > GAP || reach.is_none() {
                open.end = End::Interrupted(self.stamp);
            } else {
                open.duration += elapsed;
                if reach == Some(Reach::Internet) {
                    open.end = End::Recovered(stamp);
                }
            }
        }
        if let Some(initial) = reach.filter(|&r| r != Reach::Internet)
            && self.outages.back().is_none_or(|o| o.end != End::Ongoing)
        {
            self.outages.push_back(Outage {
                start: stamp,
                initial,
                duration: Duration::ZERO,
                end: End::Ongoing,
            });
            if self.outages.len() > OUTAGE_LIMIT {
                self.outages.pop_front();
            }
        }

        let mut changed = self.tracks.is_some() != adapters.is_some();
        let mut prior: HashMap<_, _> = self
            .tracks
            .take()
            .into_iter()
            .flatten()
            .map(|t| (t.adapter.id, t))
            .collect();
        self.tracks = adapters.map(|mut rows| {
            rows.sort_by(|a, b| a.priority().cmp(&b.priority()));
            rows.into_iter()
                .map(|a| {
                    let previous = prior.remove(&a.id);
                    let active = previous.as_ref().filter(|t| t.adapter.up());
                    if active.map(|t| &t.adapter.addresses) != a.up().then_some(&a.addresses) {
                        changed = true;
                    }
                    Track::update(previous, a, at, stamp)
                })
                .collect()
        });
        // Don't carry a check across a break in the readings or a change of connection.
        if changed
            || prior.values().any(|t| t.adapter.up())
            || self.status != status
            || elapsed > GAP
            || stamp < self.stamp
        {
            self.stable_since = stamp;
        }
        self.stamp = stamp;
        self.sampled = at;
        self.status = status;
    }

    pub fn interfaces(&self) -> &[Track] {
        self.tracks.as_deref().unwrap_or_default()
    }

    pub fn fresh_at(&self, at: Instant) -> bool {
        at.checked_duration_since(self.sampled)
            .is_some_and(|age| age <= GAP)
    }

    pub fn selected(&self, id: Option<u64>) -> Option<&Track> {
        let rows = self.interfaces();
        rows.iter()
            .find(|t| Some(t.adapter.id) == id)
            .or_else(|| rows.first())
    }

    pub fn summary(&self) -> &'static str {
        self.status
            .map_or("Status unavailable", |s| s.overall().label())
    }

    pub fn guidance(&self) -> Vec<&'static str> {
        let mut notes = Vec::new();
        let active: Vec<_> = self
            .interfaces()
            .iter()
            .map(|t| &t.adapter)
            .filter(|a| a.up())
            .collect();
        if !active.is_empty() && self.status.is_some_and(|s| s.overall() != Reach::Internet) {
            if active.iter().all(|a| {
                a.addresses
                    .as_ref()
                    .is_some_and(|ip| ip.gateways.is_empty())
            }) {
                notes.push("No gateway listed on any connected adapter. Check your router or ask the network owner about access.");
            }
            if active
                .iter()
                .all(|a| a.addresses.as_ref().is_some_and(|ip| ip.dns.is_empty()))
            {
                notes.push("No DNS servers listed on any connected adapter. Ask the network owner how names should be looked up.");
            }
        }
        if active
            .iter()
            .any(|a| a.kind == Kind::Wifi && matches!(a.signal, Signal::Dbm(v) if v < -74))
        {
            notes.push(
                "Weak Wi-Fi on a connected adapter. If you use Wi-Fi, move closer to the router or try a cable.",
            );
        }
        notes
    }
}

pub fn rate(value: u64) -> String {
    bits(value.saturating_mul(8))
}

fn bits(value: u64) -> String {
    let mut n = value as f64;
    for unit in ["b/s", "kb/s", "Mb/s", "Gb/s", "Tb/s", "Pb/s"] {
        if n < 1_000. || unit == "Pb/s" {
            return if n.fract() == 0. || n >= 100. {
                format!("{n:.0} {unit}")
            } else {
                format!("{n:.1} {unit}")
            };
        }
        n /= 1_000.;
    }
    unreachable!()
}

pub fn span(duration: Duration) -> String {
    let total = duration.as_secs();
    format!("{}:{:02}:{:02}", total / 3600, total / 60 % 60, total % 60)
}
