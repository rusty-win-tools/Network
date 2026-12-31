#[path = "native.rs"]
mod native;
#[path = "online.rs"]
mod online;

use anyhow::{Context, Result, bail, ensure};
use rusty_network_engine::monitor::{self, Kind, Pair, Session, Signal, Track, now, rate, span};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::Write,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    time::Instant,
};
use windows::{
    Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW},
    core::PCWSTR,
};

struct Preview {
    id: u64,
    text: String,
    detailed: bool,
}

#[derive(Default)]
pub struct Engine {
    sampler: native::Sampler,
    session: Option<Session>,
    online: online::Online,
    preview: Option<Preview>,
    sequence: u64,
}

impl Engine {
    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        match request["op"].as_str() {
            Some("review_checks" | "run_checks" | "stop_checks" | "check_status") => {
                self.online.handle(request, self.session.as_ref())
            }
            Some("assessment") => {
                self.online.poll();
                Ok(self.online.assessment(self.session.as_ref()))
            }
            Some("sample") => {
                let status = native::connectivity();
                let adapters = self.sampler.read(request["refresh"] == true);
                let (stamp, at) = (now(), Instant::now());
                let session = self.session.get_or_insert_with(|| Session::new(stamp, at));
                session.observe(stamp, at, status, adapters);
                self.online.poll();
                let mut value = snapshot(session);
                value["assessment"] = self.online.assessment(Some(session));
                Ok(value)
            }
            Some("addresses") => {
                let id = request["id"].as_str().context("Select an adapter.")?;
                let selected = self
                    .session
                    .as_ref()
                    .and_then(|s| {
                        s.interfaces()
                            .iter()
                            .find(|t| t.adapter.id.to_string() == id)
                    })
                    .context("This adapter is no longer listed.")?;
                let ip = selected
                    .adapter
                    .addresses
                    .as_ref()
                    .context("Windows did not return IP configuration for this adapter.")?;
                Ok(json!({"local":ip.local, "gateways":ip.gateways, "dns":ip.dns}))
            }
            Some("report") => {
                let detailed = request["detailed"] == true;
                ensure!(
                    !detailed || request["confirmed"] == true,
                    "Confirm including private details."
                );
                self.online.poll();
                let mut text = format!("Rusty Network · Report captured {}\n", now());
                match &self.session {
                    Some(session) => text.push_str(&local_report(session, detailed)),
                    None => text.push_str("No local Windows sample available.\n"),
                }
                self.online.append_report(&mut text, self.session.as_ref());
                self.sequence += 1;
                let result = json!({"id":self.sequence, "detailed":detailed, "text":text});
                self.preview = Some(Preview {
                    id: self.sequence,
                    text,
                    detailed,
                });
                Ok(result)
            }
            Some("dismiss_report") => {
                if self.preview.as_ref().is_some_and(|p| request["id"] == p.id) {
                    self.preview = None;
                }
                Ok(json!(true))
            }
            Some("save") => {
                let preview = self.preview.as_ref().context("Create a preview first.")?;
                ensure!(
                    request["id"] == preview.id,
                    "This preview has changed. Review the current report."
                );
                ensure!(
                    !preview.detailed || request["confirmed"] == true,
                    "Confirm saving private details."
                );
                let path = report_path(
                    Path::new(request["folder"].as_str().context("Choose a folder.")?),
                    request["name"].as_str().context("Name the report.")?,
                )?;
                let mut file = File::create_new(&path)
                    .context("Choose an unused name. Existing files are not replaced.")?;
                file.write_all(preview.text.as_bytes())?;
                file.sync_all()?;
                Ok(json!(path))
            }
            _ => bail!("Unknown network command."),
        }
    }
}

fn report_path(folder: &Path, name: &str) -> Result<PathBuf> {
    let name = name.trim();
    let leaf = Path::new(name);
    ensure!(
        leaf.file_name().is_some_and(|n| n == name)
            && leaf
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
            && !name.contains([':', '\\', '/', '<', '>', '"', '?', '*', '|'])
            && crate::store::local(&folder.join(name))
            && !folder.components().any(|c| c == Component::ParentDir),
        "Choose a new .txt file name, not a path."
    );
    let letter = folder.to_str().context("Use a local folder.")?.as_bytes()[0];
    let root = [u16::from(letter), 58, 92, 0];
    ensure!(
        matches!(unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }, 2 | 3),
        "Choose a local drive."
    );
    for parent in folder.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = parent.symlink_metadata()?;
        ensure!(
            meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
            "Choose a folder without redirects or junctions."
        );
    }
    Ok(folder.join(name))
}

#[derive(serde::Serialize)]
struct Sample {
    time: String,
    age: f64,
    rx: Option<u64>,
    tx: Option<u64>,
}

fn adapter_view(track: &Track) -> Value {
    let a = &track.adapter;
    let pair = |x: Pair| format!("{} / {}", x.rx, x.tx);
    let current = track.rate();
    let samples = track
        .points
        .iter()
        .map(|point| Sample {
            time: point.stamp.format("%H:%M:%S").to_string(),
            age: track
                .points
                .back()
                .map_or(0.0, |last| last.at.duration_since(point.at).as_secs_f64()),
            rx: point.rate.map(|r| r.rx),
            tx: point.rate.map(|r| r.tx),
        })
        .collect::<Vec<_>>();
    let peak = track
        .points
        .iter()
        .filter_map(|p| p.rate)
        .map(|p| p.rx.max(p.tx))
        .max();
    json!({
        "id":a.id.to_string(), "name":a.name, "description":a.description, "medium":a.medium(),
        "link":a.link.label(), "speed":a.up().then(|| a.speed.link()), "mtu":a.mtu,
        "signal":(a.kind == Kind::Wifi).then(|| a.signal.label()),
        "dbm":match a.signal {Signal::Dbm(value) => Some(value), _ => None},
        "restricted":a.signal == Signal::Denied,
        "bytes":pair(a.bytes), "errors":pair(a.errors), "discards":pair(a.discards),
        "receive":current.map(|p| rate(p.rx)), "send":current.map(|p| rate(p.tx)),
        "samples":samples, "peak":peak.map(rate),
        "config":a.addresses.as_ref().map(|ip|format!("{} local   ·   {} gateways   ·   {} DNS servers",ip.local.len(),ip.gateways.len(),ip.dns.len()))
    })
}

fn snapshot(session: &Session) -> Value {
    let outages = session
        .outages
        .iter()
        .rev()
        .map(|o| {
            json!({
                "start":o.start.format("%b %d · %H:%M:%S").to_string(),
                "initial":o.initial.label(), "end":o.end.label(), "duration":span(o.duration)
            })
        })
        .collect::<Vec<_>>();
    json!({
        "status":session.summary(),
        "protocol":session.status.map(|s| format!("IPv4: {}   ·   IPv6: {}", s.v4.label(), s.v6.label())),
        "time":session.stamp.format("%H:%M:%S").to_string(),
        "since":session.since.format("%b %d · %H:%M:%S").to_string(),
        "connected":session.interfaces().iter().filter(|t| t.adapter.up()).count(),
        "available":session.tracks.is_some(),
        "preferred":session.selected(None).map(|t| t.adapter.id.to_string()),
        "adapters":session.interfaces().iter().map(adapter_view).collect::<Vec<_>>(),
        "outages":outages
    })
}

fn local_report(session: &Session, detailed: bool) -> String {
    use std::fmt::Write;
    let mut text = format!(
        "Local snapshot {}\nSampling since {}\nWindows: {}\n{}\n",
        session.stamp,
        session.since,
        session.summary(),
        if detailed {
            "PRIVATE: includes adapter names, descriptions and IP configuration."
        } else {
            "Redacted: adapter names, descriptions, identifiers and IP addresses omitted."
        }
    );
    if !session.fresh_at(Instant::now()) {
        text.push_str("Historical sample; refresh for current status.\n");
    }
    if let Some(s) = session.status {
        writeln!(text, "IPv4: {} | IPv6: {}", s.v4.label(), s.v6.label()).unwrap();
    }
    text.push_str("\nAdapters · Receive / send\n");
    if session.interfaces().is_empty() {
        text.push_str(if session.tracks.is_some() {
            "No adapters listed.\n"
        } else {
            "Adapter data unavailable.\n"
        });
    }
    for (index, row) in session.interfaces().iter().enumerate() {
        let a = &row.adapter;
        writeln!(
            text,
            "{}. {} · {} · MTU {}",
            index + 1,
            a.medium(),
            a.link.label(),
            a.mtu
        )
        .unwrap();
        if detailed {
            writeln!(text, "  Name: {} · {}", a.name, a.description).unwrap();
        }
        if a.up() {
            writeln!(text, "  Link: {}", a.speed.link()).unwrap();
        }
        if a.kind == Kind::Wifi {
            writeln!(text, "  Signal: {}", a.signal.label()).unwrap();
        }
        if let Some(r) = row.rate() {
            writeln!(text, "  Traffic: {} / {}", rate(r.rx), rate(r.tx)).unwrap();
        }
        writeln!(
            text,
            "  Bytes: {} / {} · Errors: {} / {} · Discards: {} / {}",
            a.bytes.rx, a.bytes.tx, a.errors.rx, a.errors.tx, a.discards.rx, a.discards.tx
        )
        .unwrap();
        if let Some(ip) = &a.addresses {
            let list = |values: &[String]| {
                if detailed && !values.is_empty() {
                    values.join(", ")
                } else {
                    values.len().to_string()
                }
            };
            writeln!(
                text,
                "  Local addresses: {} · Gateways: {} · DNS servers: {}",
                list(&ip.local),
                list(&ip.gateways),
                list(&ip.dns)
            )
            .unwrap();
        } else {
            text.push_str("  IP configuration unavailable.\n");
        }
    }
    writeln!(
        text,
        "\nWindows internet loss · {} observed periods",
        session.outages.len()
    )
    .unwrap();
    for o in &session.outages {
        writeln!(
            text,
            "{} · {} · {} · {}",
            o.start,
            o.initial.label(),
            span(o.duration),
            o.end.label()
        )
        .unwrap();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use monitor::{Adapter, Addresses, Link, Reach, Stamp, Status};
    use std::time::Duration;

    fn fixture(bytes: u64) -> Adapter {
        Adapter {
            id: 42,
            name: "Desk LAN".into(),
            description: "Private description".into(),
            kind: Kind::Ethernet,
            hardware: true,
            link: Link::Up,
            speed: Pair::default(),
            bytes: Pair { rx: bytes, tx: 200 },
            errors: Pair::default(),
            discards: Pair::default(),
            mtu: 1500,
            signal: Signal::NotConnected,
            addresses: Some(Addresses {
                local: vec!["192.0.2.51/24".into()],
                ..Addresses::default()
            }),
        }
    }

    #[test]
    fn avoid_reporting_rates_across_resets_and_sleep() {
        let start = Instant::now();
        let stamp = Stamp::parse_from_rfc3339("2026-01-01T00:00:00Z").unwrap();
        let mut session = Session::new(stamp, start);
        for (second, bytes, expected) in [
            (0, 10, None),
            (2, 260, Some("1 kb/s")),
            (3, 1, None),
            (10, 50, None),
        ] {
            let dt = Duration::from_secs(second);
            session.observe(stamp + dt, start + dt, None, Some(vec![fixture(bytes)]));
            assert_eq!(
                snapshot(&session)["adapters"][0]["receive"].as_str(),
                expected
            );
        }
        assert!(session.outages.is_empty());
    }

    #[test]
    fn addresses_are_opt_in_and_never_in_the_default_report() {
        let start = Instant::now();
        let stamp = Stamp::parse_from_rfc3339("2026-01-01T00:00:00Z").unwrap();
        let mut session = Session::new(stamp, start);
        session.observe(
            stamp,
            start,
            Some(Status {
                v4: Reach::Local,
                v6: Reach::Disconnected,
            }),
            Some(vec![fixture(10)]),
        );
        assert!(!snapshot(&session).to_string().contains("192.0.2.51"));
        assert!(
            snapshot(&session)["adapters"][0]["config"]
                .as_str()
                .unwrap()
                .contains("1 local")
        );
        let mut engine = Engine {
            session: Some(session),
            ..Default::default()
        };
        assert!(
            engine
                .handle(&json!({"op":"addresses", "id":"43"}))
                .is_err()
        );
        assert_eq!(
            engine
                .handle(&json!({"op":"addresses", "id":"42"}))
                .unwrap()["local"][0],
            "192.0.2.51/24"
        );
        let report = engine.handle(&json!({"op":"report"})).unwrap();
        let text = report["text"].as_str().unwrap();
        assert!(text.contains("1 observed periods") && text.contains("No gateway"));
        for omitted in ["192.0.2.51", "Desk LAN", "Private description"] {
            assert!(!text.contains(omitted));
        }
        assert!(
            engine
                .handle(&json!({"op":"report","detailed":true}))
                .is_err()
        );
        let private = engine
            .handle(&json!({"op":"report","detailed":true,"confirmed":true}))
            .unwrap();
        assert!(private["text"].as_str().unwrap().contains("192.0.2.51/24"));
        let save = json!({"op":"save","id":private["id"]});
        assert!(
            engine
                .handle(&save)
                .unwrap_err()
                .to_string()
                .contains("Confirm")
        );
        engine
            .handle(&json!({"op":"dismiss_report","id":report["id"]}))
            .unwrap();
        assert!(engine.preview.is_some());
        engine
            .handle(&json!({"op":"dismiss_report","id":private["id"]}))
            .unwrap();
        assert!(engine.preview.is_none());
        assert!(report_path(Path::new(r"C:\fixture"), r"..\other.txt").is_err());
    }

    #[test]
    fn report_without_a_local_sample_is_offline_and_frozen() {
        let mut engine = Engine::default();
        let report = engine.handle(&json!({"op":"report"})).unwrap();
        let text = report["text"].as_str().unwrap();
        assert!(
            text.contains("No local Windows sample")
                && text.contains("No completed or cancelled checks")
        );
        assert!(engine.session.is_none());
        let update = engine.handle(&json!({"op":"report"})).unwrap();
        assert_ne!(report["id"], update["id"]);
        assert!(
            engine
                .handle(&json!({"op":"save","id":report["id"]}))
                .unwrap_err()
                .to_string()
                .contains("changed")
        );
    }
}
