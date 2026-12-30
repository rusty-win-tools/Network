use crate::{
    checks::{Checks, Measurement, Outcome, Trial},
    monitor::{
        Adapter, Addresses, End, Kind, Link, OUTAGE_LIMIT, Pair, Reach, Session, Signal, Stamp,
        Status, WINDOW,
    },
    report::Preview,
};
use std::time::{Duration, Instant};

fn stamp(second: u64) -> Stamp {
    Stamp::parse_from_rfc3339("2025-01-01T00:00:00Z").unwrap() + Duration::from_secs(second)
}

fn fixture(id: u64) -> Adapter {
    Adapter {
        id,
        name: format!("Fixture-NIC-{id}"),
        description: "Synthetic driver".into(),
        hardware: true,
        kind: Kind::Ethernet,
        link: Link::Up,
        speed: Pair {
            rx: 100_000_000,
            tx: 10_000_000,
        },
        bytes: Pair { rx: 3000, tx: 600 },
        errors: Pair::default(),
        discards: Pair::default(),
        mtu: 1500,
        signal: Signal::NotConnected,
        addresses: Some(Addresses::default()),
    }
}

fn state(reach: Reach) -> Status {
    Status {
        v4: reach,
        v6: Reach::Disconnected,
    }
}

#[test]
fn rates_follow_adapter_identity_across_reordering_and_uneven_time() {
    let start = Instant::now();
    let mut session = Session::new(stamp(0), start);
    let mut ethernet = fixture(1);
    let mut wifi = fixture(2);
    wifi.kind = Kind::Wifi;
    wifi.addresses
        .as_mut()
        .unwrap()
        .gateways
        .push("192.0.2.1".into());
    session.observe(
        stamp(0),
        start,
        None,
        Some(vec![ethernet.clone(), wifi.clone()]),
    );
    assert_eq!(session.selected(None).unwrap().adapter.id, 2);
    assert!(session.selected(Some(1)).unwrap().rate().is_none());

    ethernet
        .addresses
        .as_mut()
        .unwrap()
        .gateways
        .push("192.0.2.2".into());
    ethernet.bytes = Pair { rx: 3300, tx: 750 };
    wifi.bytes = Pair { rx: 4500, tx: 900 };
    wifi.name = "Renamed".into();
    session.observe(
        stamp(1),
        start + Duration::from_millis(1500),
        None,
        Some(vec![wifi, ethernet]),
    );
    let auto = session.selected(None).unwrap();
    assert_eq!(auto.adapter.id, 1);
    assert_eq!(auto.rate(), Some(Pair { rx: 200, tx: 100 }));
    assert_eq!(
        session.selected(Some(2)).unwrap().rate(),
        Some(Pair { rx: 1000, tx: 200 })
    );
}

#[test]
fn counter_resets_link_changes_and_sleep_break_the_series() {
    let start = Instant::now();
    let mut session = Session::new(stamp(0), start);
    for (second, rx, link, expected) in [
        (0, 9000, Link::Up, None),
        (1, 10, Link::Up, None),
        (2, 25, Link::Up, Some(15)),
        (3, 25, Link::Down, None),
        (4, 45, Link::Up, None),
        (65, 9000, Link::Up, None),
        (66, 9000, Link::Up, Some(0)),
        (130, 12_000, Link::Up, None),
    ] {
        let mut adapter = fixture(7);
        adapter.bytes.rx = rx;
        adapter.link = link;
        session.observe(
            stamp(second),
            start + Duration::from_secs(second),
            None,
            Some(vec![adapter]),
        );
        assert_eq!(session.interfaces()[0].rate().map(|r| r.rx), expected);
    }
    let retained = &session.interfaces()[0].points;
    assert_eq!(retained.len(), 3);
    assert!(
        retained
            .back()
            .unwrap()
            .at
            .duration_since(retained.front().unwrap().at)
            <= WINDOW
    );
}

#[test]
fn outage_observation_handles_loss_at_start_recovery_and_unknown_periods() {
    let start = Instant::now();
    let mut session = Session::new(stamp(0), start);
    for (second, reach) in [
        (0, Some(Reach::Local)),
        (1, Some(Reach::NoTraffic)),
        (3, Some(Reach::Internet)),
        (4, Some(Reach::Disconnected)),
        (5, None),
        (6, Some(Reach::Local)),
        (7, Some(Reach::Local)),
        (120, Some(Reach::Local)),
    ] {
        session.observe(
            stamp(second),
            start + Duration::from_secs(second),
            reach.map(state),
            None,
        );
    }
    let events = &session.outages;
    assert_eq!(events.len(), 4);
    assert_eq!(events[0].initial, Reach::Local);
    assert_eq!(events[0].duration, Duration::from_secs(3));
    assert_eq!(events[0].end, End::Recovered(stamp(3)));
    assert_eq!(events[1].end, End::Interrupted(stamp(4)));
    assert_eq!(events[2].end, End::Interrupted(stamp(7)));
    assert_eq!(events[2].duration, Duration::from_secs(1));
    assert_eq!(events[3].start, stamp(120));
    assert_eq!(events[3].end, End::Ongoing);
}

#[test]
fn bounded_history_evicts_oldest_without_losing_the_live_outage() {
    let start = Instant::now();
    let mut session = Session::new(stamp(0), start);
    for second in 0..=2 * OUTAGE_LIMIT as u64 {
        let status = if second % 2 == 0 {
            Reach::Disconnected
        } else {
            Reach::Internet
        };
        session.observe(
            stamp(second),
            start + Duration::from_secs(second),
            Some(state(status)),
            None,
        );
    }
    assert_eq!(session.outages.len(), OUTAGE_LIMIT);
    assert_eq!(session.outages.front().unwrap().start, stamp(2));
    assert_eq!(session.outages.back().unwrap().end, End::Ongoing);
}

#[test]
fn guidance_distinguishes_known_configuration_gaps_from_missing_permission() {
    let start = Instant::now();
    let mut session = Session::new(stamp(0), start);
    let mut wifi = fixture(7);
    wifi.kind = Kind::Wifi;
    wifi.signal = Signal::Dbm(-82);
    let local = Some(state(Reach::Local));
    session.observe(stamp(0), start, local, Some(vec![wifi.clone()]));
    let notes = session.guidance().join(" ");
    assert!(
        notes.contains("No gateway") && notes.contains("No DNS") && notes.contains("Weak Wi-Fi")
    );
    wifi.signal = Signal::Denied;
    wifi.addresses = None;
    session.observe(
        stamp(1),
        start + Duration::from_secs(1),
        local,
        Some(vec![wifi]),
    );
    let notes = session.guidance().join(" ");
    assert!(
        !notes.contains("No gateway") && !notes.contains("No DNS") && !notes.contains("Weak Wi-Fi")
    );
}

#[test]
fn report_is_a_snapshot_with_allow_listed_fields_and_no_identifiers_by_default() {
    let start = Instant::now();
    let mut session = Session::new(stamp(0), start);
    let mut adapter = fixture(829_347_651);
    adapter.addresses = Some(Addresses {
        local: vec!["192.0.2.9/24".into(), "2001:db8::42/64".into()],
        gateways: vec!["192.0.2.1".into()],
        dns: vec!["2001:db8::53%9".into()],
    });
    session.observe(
        stamp(0),
        start,
        Some(state(Reach::Local)),
        Some(vec![adapter]),
    );
    let mut checks = Checks::default();
    checks.history.push_back(Trial {
        stamp: stamp(1),
        phases: [
            Outcome::Resolved,
            Outcome::Status(302),
            Outcome::Secure(204),
        ]
        .map(|outcome| {
            Some(Measurement {
                outcome,
                elapsed: Duration::from_millis(120),
            })
        }),
    });
    let redacted = Preview::capture(Some(&session), &checks, false);
    let detailed = Preview::capture(Some(&session), &checks, true);
    for value in [
        "Fixture-NIC",
        "829347651",
        "Synthetic driver",
        "192.0.2.9",
        "192.0.2.1",
        "2001:db8::42",
        "2001:db8::53%9",
    ] {
        assert!(!redacted.text.contains(value));
        assert!(detailed.text.contains(value));
    }
    session.observe(
        stamp(2),
        start + Duration::from_secs(2),
        Some(state(Reach::Internet)),
        None,
    );
    checks.history.clear();
    assert!(redacted.text.contains("Local: 2 configured"));
    assert!(redacted.text.contains("Possible sign-in"));
    assert!(redacted.text.contains("120 ms"));
    assert!(redacted.text.contains("Ongoing"));
    assert!(!redacted.text.contains("Recovered"));
}
