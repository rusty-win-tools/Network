use crate::monitor::{Stamp, now};
use pulse_ui::egui::Context;
use reqwest::{Client, Response, redirect, retry};
use std::{collections::VecDeque, io, net::SocketAddr, sync::mpsc, time::Duration};
use tokio::{
    runtime::{Builder, Runtime},
    sync::oneshot,
    time::{Instant, sleep, timeout},
};

const TEST_HOST: &str = "www.msftconnecttest.com";
pub const HTTP_URL: &str = "http://www.msftconnecttest.com/connecttest.txt";
pub const HTTPS_URL: &str = "https://www.microsoft.com/";
const EXPECTED: &[u8] = b"Microsoft Connect Test";
pub const LIMIT: usize = 60;
pub const DEADLINE: Duration = Duration::from_secs(5);
pub const PAUSE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Count {
    #[default]
    Once,
    Three,
    Five,
}

impl Count {
    pub fn rounds(self) -> usize {
        match self {
            Self::Once => 1,
            Self::Three => 3,
            Self::Five => 5,
        }
    }

    pub fn budget(self) -> u64 {
        let n = self.rounds() as u64;
        n * 3 * DEADLINE.as_secs() + (n - 1) * PAUSE.as_secs()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Dns,
    Http,
    Https,
}

impl Phase {
    pub const ALL: [Self; 3] = [Self::Dns, Self::Http, Self::Https];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dns => "DNS",
            Self::Http => "HTTP",
            Self::Https => "HTTPS",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Resolved,
    LookupFailed,
    Expected,
    Changed,
    Status(u16),
    Secure(u16),
    ClientError,
    TransportError,
    BodyError,
    Timeout,
    Skipped,
    Cancelled,
}

impl Outcome {
    pub fn label(self) -> String {
        match self {
            Self::Resolved => "Resolved".into(),
            Self::LookupFailed => "Lookup failed".into(),
            Self::Expected => "200 · Exact match".into(),
            Self::Changed => "200 · Body changed".into(),
            Self::Status(code @ 300..=399) => format!("{code} · Redirect blocked"),
            Self::Status(511) => "511 · Sign-in required".into(),
            Self::Status(code) => format!("HTTP {code}"),
            Self::Secure(code) => format!("TLS connected · {code}"),
            Self::ClientError => "Client unavailable".into(),
            Self::TransportError => "Request failed".into(),
            Self::BodyError => "Incomplete response".into(),
            Self::Timeout => "Timed out".into(),
            Self::Skipped => "Skipped · DNS failed".into(),
            Self::Cancelled => "Cancelled".into(),
        }
    }

    pub fn success(self) -> bool {
        matches!(self, Self::Resolved | Self::Expected | Self::Secure(_))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Measurement {
    pub outcome: Outcome,
    pub elapsed: Duration,
}

impl Measurement {
    pub fn time(self) -> String {
        if self.outcome == Outcome::Skipped {
            "—".into()
        } else {
            ms(self.elapsed)
        }
    }
}

#[derive(Clone, Debug)]
pub struct Trial {
    pub stamp: Stamp,
    pub phases: [Option<Measurement>; 3],
}

impl Trial {
    pub fn get(&self, phase: Phase) -> Option<Measurement> {
        self.phases[phase as usize]
    }

    pub fn secure_time(&self) -> Option<Duration> {
        self.get(Phase::Https)
            .filter(|m| m.outcome.success())
            .map(|m| m.elapsed)
    }

    pub fn diagnosis(&self) -> (&'static str, &'static str) {
        let [dns, http, https] = self.phases.map(|p| p.map(|m| m.outcome));
        if [dns, http, https].contains(&Some(Outcome::Cancelled)) {
            return (
                "Cancelled",
                "No more checks will run. Completed phases are shown below.",
            );
        }
        let Some(https) = https else {
            return ("In progress", "Waiting for the remaining phases.");
        };
        if [dns, http, Some(https)].contains(&Some(Outcome::ClientError)) {
            return (
                "Client unavailable",
                "Windows could not initialize the HTTP client. No conclusion about internet access.",
            );
        }
        if dns != Some(Outcome::Resolved) {
            return if https.success() {
                (
                    "DNS issue",
                    "The test name did not resolve, but HTTPS worked. The Windows test domain may be filtered.",
                )
            } else {
                (
                    "Lookup failed",
                    "Check the active link and DNS configuration. HTTPS also failed; ask about VPN or proxy requirements.",
                )
            };
        }
        if matches!(
            http,
            Some(Outcome::Changed | Outcome::Status(300..=399 | 511))
        ) {
            return (
                "Possible sign-in",
                "The Windows test returned different content or a redirect. Check the Windows sign-in prompt. A filter can cause this too.",
            );
        }
        if !https.success() {
            return (
                "HTTPS failed",
                "The secure request failed. Check the clock, trust settings, VPN or proxy. A blocked test host is not proof of an outage.",
            );
        }
        if http != Some(Outcome::Expected) {
            return (
                "HTTP unavailable",
                "HTTPS connected, but the Windows HTTP test failed. A policy may block plain HTTP.",
            );
        }
        if matches!(https, Outcome::Secure(400..)) {
            return (
                "HTTPS reachable",
                "TLS connected but the site returned an error. The Windows HTTP response was as expected.",
            );
        }
        (
            "Checks passed",
            "The expected HTTP text arrived and a certificate-verified HTTPS connection received a response.",
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Testing(Phase),
    Waiting,
    Complete,
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct Batch {
    pub count: Count,
    pub trials: Vec<Trial>,
    pub stage: Stage,
    pub step_start: Instant,
}

impl Batch {
    pub fn progress(&self) -> String {
        let n = self.trials.len();
        let total = self.count.rounds();
        match self.stage {
            Stage::Testing(phase) => format!(
                "Round {n} of {total} · {} · {:.1} s",
                phase.label(),
                self.step_start.elapsed().as_secs_f32()
            ),
            Stage::Waiting => format!(
                "Round {n} of {total} · Next in {:.1} s",
                PAUSE
                    .saturating_sub(self.step_start.elapsed())
                    .as_secs_f32()
            ),
            Stage::Complete => format!("{n} of {total} complete"),
            Stage::Cancelled => format!("Cancelled · {n} of {total} started"),
        }
    }
}

pub struct Stats {
    pub connected: usize,
    pub median: Option<Duration>,
    pub jitter: Option<Duration>,
}

impl Stats {
    pub fn from_trials(trials: &[Trial]) -> Self {
        let mut times: Vec<_> = trials.iter().filter_map(Trial::secure_time).collect();
        times.sort_unstable();
        let connected = times.len();
        let median =
            (connected > 0).then(|| (times[(connected - 1) / 2] + times[connected / 2]) / 2);
        // Never bridge a failed attempt when measuring adjacent round-to-round variation.
        let mut count = 0;
        let mut delta = Duration::ZERO;
        for pair in trials.windows(2) {
            if let (Some(a), Some(b)) = (pair[0].secure_time(), pair[1].secure_time()) {
                count += 1;
                delta += a.abs_diff(b);
            }
        }
        Self {
            connected,
            median,
            jitter: (count > 0).then(|| delta / count),
        }
    }
}

pub fn ms(elapsed: Duration) -> String {
    let n = elapsed.as_secs_f64() * 1000.;
    if n < 0.1 {
        "<0.1 ms".into()
    } else if n < 100. {
        format!("{n:.1} ms")
    } else {
        format!("{n:.0} ms")
    }
}

trait Probe {
    async fn run(&mut self, phase: Phase) -> Outcome;
}

#[derive(Default)]
struct Microsoft {
    addresses: Vec<SocketAddr>,
}

fn direct_client() -> reqwest::ClientBuilder {
    Client::builder()
        .no_proxy()
        .http1_only()
        .redirect(redirect::Policy::none())
        .retry(retry::never())
        .pool_max_idle_per_host(0)
        .timeout(DEADLINE)
}

impl Probe for Microsoft {
    async fn run(&mut self, phase: Phase) -> Outcome {
        if phase == Phase::Dns {
            self.addresses.clear();
            if let Ok(results) = tokio::net::lookup_host((TEST_HOST, 80)).await {
                self.addresses.extend(results.take(8));
            }
            return if self.addresses.is_empty() {
                Outcome::LookupFailed
            } else {
                Outcome::Resolved
            };
        }
        let mut client = direct_client();
        if phase == Phase::Http {
            // Reuse only the system resolver's result for this round and this fixed HTTP name.
            if self.addresses.is_empty() {
                return Outcome::Skipped;
            }
            client = client.resolve_to_addrs(TEST_HOST, &self.addresses);
        }
        let Ok(client) = client.build() else {
            return Outcome::ClientError;
        };
        let request = if phase == Phase::Http {
            client.get(HTTP_URL)
        } else {
            client.head(HTTPS_URL)
        };
        match request.send().await {
            Ok(response) if phase == Phase::Https => Outcome::Secure(response.status().as_u16()),
            Ok(response) => verify_http(response).await,
            Err(e) if e.is_timeout() => Outcome::Timeout,
            Err(_) => Outcome::TransportError,
        }
    }
}

async fn verify_http(mut response: Response) -> Outcome {
    let code = response.status().as_u16();
    if code != 200 {
        return Outcome::Status(code);
    }
    if response
        .content_length()
        .is_some_and(|len| len != EXPECTED.len() as u64)
    {
        return Outcome::Changed;
    }
    // Compare incrementally. Never collect, render or save portal content or redirect targets.
    let mut remaining = EXPECTED;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => match remaining.strip_prefix(chunk.as_ref()) {
                Some(rest) => remaining = rest,
                None => return Outcome::Changed,
            },
            Ok(None) if remaining.is_empty() => return Outcome::Expected,
            Ok(None) => return Outcome::Changed,
            Err(e) if e.is_timeout() => return Outcome::Timeout,
            Err(_) => return Outcome::BodyError,
        }
    }
}

async fn execute(
    probe: &mut impl Probe,
    count: Count,
    mut stop: oneshot::Receiver<()>,
    mut emit: impl FnMut(&Batch),
) {
    let mut batch = Batch {
        count,
        trials: Vec::new(),
        stage: Stage::Waiting,
        step_start: Instant::now(),
    };
    for round in 0..count.rounds() {
        if round > 0 {
            batch.stage = Stage::Waiting;
            batch.step_start = Instant::now();
            emit(&batch);
            tokio::select! {
                biased;
                _ = &mut stop => {
                    batch.stage = Stage::Cancelled;
                    emit(&batch);
                    return;
                }
                _ = sleep(PAUSE) => {}
            }
        }
        batch.trials.push(Trial {
            stamp: now(),
            phases: [None; 3],
        });
        for phase in Phase::ALL {
            if phase == Phase::Http
                && batch.trials[round]
                    .get(Phase::Dns)
                    .is_none_or(|m| !m.outcome.success())
            {
                batch.trials[round].phases[phase as usize] = Some(Measurement {
                    outcome: Outcome::Skipped,
                    elapsed: Duration::ZERO,
                });
                continue;
            }
            batch.stage = Stage::Testing(phase);
            batch.step_start = Instant::now();
            emit(&batch);
            let outcome = tokio::select! {
                biased;
                _ = &mut stop => Outcome::Cancelled,
                result = timeout(DEADLINE, probe.run(phase)) => result.unwrap_or(Outcome::Timeout),
            };
            batch.trials[round].phases[phase as usize] = Some(Measurement {
                outcome,
                elapsed: batch.step_start.elapsed(),
            });
            if outcome == Outcome::Cancelled {
                batch.stage = Stage::Cancelled;
                emit(&batch);
                return;
            }
        }
    }
    batch.stage = Stage::Complete;
    emit(&batch);
}

struct Job {
    updates: mpsc::Receiver<Batch>,
    stop: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
pub struct Checks {
    runtime: Option<Runtime>,
    job: Option<Job>,
    pub latest: Option<Batch>,
    pub history: VecDeque<Trial>,
}

impl Checks {
    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    pub fn stopping(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.stop.is_none())
    }

    pub fn start(&mut self, ctx: &Context, count: Count) -> io::Result<()> {
        if self.running() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if self.runtime.is_none() {
            self.runtime = Some(
                Builder::new_multi_thread()
                    .worker_threads(1)
                    .max_blocking_threads(2)
                    .enable_all()
                    .build()?,
            );
        }
        let (send, updates) = mpsc::channel();
        let (stop, cancel) = oneshot::channel();
        let ctx = ctx.clone();
        self.runtime.as_ref().unwrap().spawn(async move {
            execute(&mut Microsoft::default(), count, cancel, |batch| {
                if send.send(batch.clone()).is_ok() {
                    ctx.request_repaint();
                }
            })
            .await;
        });
        self.job = Some(Job {
            updates,
            stop: Some(stop),
        });
        self.latest = None;
        Ok(())
    }

    pub fn cancel(&mut self) {
        if let Some(stop) = self.job.as_mut().and_then(|j| j.stop.take()) {
            let _ = stop.send(());
        }
    }

    pub fn poll(&mut self) -> Option<&'static str> {
        let job = self.job.as_ref()?;
        loop {
            match job.updates.try_recv() {
                Ok(batch) => {
                    let stage = batch.stage;
                    self.latest = Some(batch);
                    if matches!(stage, Stage::Complete | Stage::Cancelled) {
                        self.history
                            .extend(self.latest.as_ref().unwrap().trials.iter().cloned());
                        while self.history.len() > LIMIT {
                            self.history.pop_front();
                        }
                        self.job = None;
                        return Some(if stage == Stage::Complete {
                            "Online checks complete"
                        } else {
                            "Online checks cancelled"
                        });
                    }
                }
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.job = None;
                    self.latest = None;
                    return Some("Check worker stopped. Review the request to retry.");
                }
            }
        }
    }
}

impl Drop for Checks {
    fn drop(&mut self) {
        self.cancel();
        if let Some(runtime) = self.runtime.take() {
            // An OS resolver operation may be finishing on a blocking thread.
            runtime.shutdown_background();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct Script(VecDeque<(Phase, u64, Outcome)>);

    impl Probe for Script {
        async fn run(&mut self, phase: Phase) -> Outcome {
            let (expected, delay, outcome) = self.0.pop_front().expect("unexpected request");
            assert_eq!(phase, expected);
            sleep(Duration::from_millis(delay)).await;
            outcome
        }
    }

    async fn scripted(count: Count, steps: Vec<(Phase, u64, Outcome)>) -> Vec<Batch> {
        let mut script = Script(steps.into());
        let (_cancel, rx) = oneshot::channel();
        let mut events = Vec::new();
        execute(&mut script, count, rx, |batch| events.push(batch.clone())).await;
        assert!(script.0.is_empty());
        events
    }

    #[tokio::test]
    async fn compares_the_exact_body_not_just_status_or_length() {
        for (status, body, expected) in [
            (200, "Microsoft Connect Test", Outcome::Expected),
            (200, "Microsoft Connect Text", Outcome::Changed),
            (200, "Microsoft Connect Test - sign in", Outcome::Changed),
            (200, "", Outcome::Changed),
            (511, "Fixture sign-in", Outcome::Status(511)),
            (503, "Temporarily unavailable", Outcome::Status(503)),
        ] {
            let response = http::Response::builder().status(status).body(body).unwrap();
            assert_eq!(verify_http(response.into()).await, expected);
        }
    }

    #[tokio::test]
    async fn direct_http_client_never_follows_the_loopback_fixture_redirect() {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let url = format!("http://{}/fixture", listener.local_addr().unwrap());
        let server = async move {
            let (mut connection, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let mut used = 0;
            while !request[..used].ends_with(b"\r\n\r\n") {
                let n = connection.read(&mut request[used..]).await.unwrap();
                assert!(n > 0);
                used += n;
            }
            assert!(request.starts_with(b"GET /fixture HTTP/1.1\r\n"));
            connection.write_all(b"HTTP/1.1 302 Found\r\nLocation: /not-followed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        };
        let client = async {
            let response = direct_client()
                .build()
                .unwrap()
                .get(url)
                .send()
                .await
                .unwrap();
            assert_eq!(verify_http(response).await, Outcome::Status(302));
        };
        timeout(Duration::from_secs(10), async {
            tokio::join!(server, client)
        })
        .await
        .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn timed_out_lookup_skips_http_but_not_independent_https() {
        let events = scripted(
            Count::Once,
            vec![
                (Phase::Dns, 20_000, Outcome::Resolved),
                (Phase::Https, 150, Outcome::Secure(200)),
            ],
        )
        .await;
        let result = events.last().unwrap();
        let trial = &result.trials[0];
        assert_eq!(result.stage, Stage::Complete);
        let dns = trial.get(Phase::Dns).unwrap();
        assert_eq!(dns.outcome, Outcome::Timeout);
        assert!(dns.elapsed >= DEADLINE && dns.elapsed < DEADLINE + Duration::from_millis(10));
        assert_eq!(trial.get(Phase::Http).unwrap().outcome, Outcome::Skipped);
        assert!(trial.secure_time().is_some());
        assert_eq!(trial.diagnosis().0, "DNS issue");
    }

    #[tokio::test(start_paused = true)]
    async fn repeats_only_the_selected_rounds_with_phase_updates_and_distinct_results() {
        let start = Instant::now();
        let events = scripted(
            Count::Three,
            vec![
                (Phase::Dns, 10, Outcome::Resolved),
                (Phase::Http, 20, Outcome::Changed),
                (Phase::Https, 40, Outcome::Secure(302)),
                (Phase::Dns, 10, Outcome::Resolved),
                (Phase::Http, 20, Outcome::Expected),
                (Phase::Https, 20_000, Outcome::Secure(200)),
                (Phase::Dns, 10, Outcome::Resolved),
                (Phase::Http, 20, Outcome::Expected),
                (Phase::Https, 100, Outcome::Secure(200)),
            ],
        )
        .await;
        let result = events.last().unwrap();
        assert_eq!(
            events.iter().filter(|b| b.stage == Stage::Waiting).count(),
            2
        );
        assert_eq!(events[1].stage, Stage::Testing(Phase::Http));
        assert!(events[1].trials[0].get(Phase::Dns).is_some());
        assert!(start.elapsed() >= PAUSE * 2 + DEADLINE);
        assert_eq!(result.trials.len(), 3);
        assert_eq!(result.trials[0].diagnosis().0, "Possible sign-in");
        assert_eq!(result.trials[1].diagnosis().0, "HTTPS failed");
        assert_eq!(result.trials[2].diagnosis().0, "Checks passed");
        assert!(Stats::from_trials(&result.trials).jitter.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_interrupts_an_active_phase_without_starting_more_requests() {
        let (stop, rx) = oneshot::channel();
        let mut script = Script(VecDeque::from([(Phase::Dns, 3_000, Outcome::Resolved)]));
        let mut events = Vec::new();
        let job = execute(&mut script, Count::Five, rx, |batch| {
            events.push(batch.clone())
        });
        tokio::join!(job, async {
            sleep(Duration::from_millis(50)).await;
            stop.send(()).unwrap();
        });
        let result = events.last().unwrap();
        assert_eq!(result.stage, Stage::Cancelled);
        assert_eq!(result.trials.len(), 1);
        let trial = &result.trials[0];
        let dns = trial.get(Phase::Dns).unwrap();
        assert_eq!(dns.outcome, Outcome::Cancelled);
        assert!(dns.elapsed < Duration::from_secs(1));
        assert!(trial.get(Phase::Http).is_none() && trial.get(Phase::Https).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_the_pause_preserves_finished_work_once() {
        let (stop, rx) = oneshot::channel();
        let (send, updates) = mpsc::channel();
        let mut checks = Checks::default();
        checks.job = Some(Job {
            updates,
            stop: Some(stop),
        });
        let mut script = Script(VecDeque::from([
            (Phase::Dns, 5, Outcome::Resolved),
            (Phase::Http, 15, Outcome::Expected),
            (Phase::Https, 50, Outcome::Secure(200)),
        ]));
        execute(&mut script, Count::Three, rx, |batch| {
            send.send(batch.clone()).unwrap();
            if batch.stage == Stage::Waiting {
                checks.cancel();
            }
        })
        .await;
        assert!(checks.poll().is_some());
        assert!(checks.poll().is_none());
        assert!(!checks.running());
        assert_eq!(checks.history.len(), 1);
        assert_eq!(checks.history[0].diagnosis().0, "Checks passed");
        assert_eq!(checks.latest.as_ref().unwrap().stage, Stage::Cancelled);
    }

    #[test]
    fn jitter_excludes_failed_samples_and_never_bridges_them() {
        let trials = [100, 130, 0, 500, 560].map(|millis| Trial {
            stamp: Stamp::parse_from_rfc3339("2025-01-01T00:00:00Z").unwrap(),
            phases: [
                None,
                None,
                Some(Measurement {
                    outcome: if millis == 0 {
                        Outcome::Timeout
                    } else {
                        Outcome::Secure(204)
                    },
                    elapsed: Duration::from_millis(millis),
                }),
            ],
        });
        let stats = Stats::from_trials(&trials);
        assert_eq!(stats.connected, 4);
        assert_eq!(stats.median, Some(Duration::from_millis(315)));
        assert_eq!(stats.jitter, Some(Duration::from_millis(45)));
    }
}
