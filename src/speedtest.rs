//! The Speed Test page's measuring (Nova mode): against Cloudflare's speed test
//! (speed.cloudflare.com, free and open to anyone), on a press. The ping as Cloudflare's
//! server measures the round trip; downloading with 6 connections at once for 10 s, and
//! uploading with 4 for 8 s, the first 2 s of each left out (the connections still getting up
//! to speed); never more than 400 MB down or 100 MB up. Who the connection is with (the
//! company, from ipinfo.io) and the address, alongside. All in the background.

use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BASE: &str = "https://speed.cloudflare.com";
const DOWN_FOR: Duration = Duration::from_secs(10);
const UP_FOR: Duration = Duration::from_secs(8);
/// Left out at the start of each (getting up to speed).
const RAMP: Duration = Duration::from_secs(2);
const DOWN_MOST: u64 = 400_000_000;
const UP_MOST: u64 = 100_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Ping,
    Download,
    Upload,
    Done,
    Failed,
}

/// Where a test is, and what it found so far.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub phase: Phase,
    pub ping_ms: Option<f32>,
    pub jitter_ms: Option<f32>,
    pub down_mbps: Option<f32>,
    pub up_mbps: Option<f32>,
    /// The speed right now (for the gauge), while downloading or uploading.
    pub now_mbps: f32,
    /// How far through the current phase (0 to 1).
    pub through: f32,
    pub ip: Option<String>,
    pub company: Option<String>,
    /// The server measured against (its city).
    pub server: Option<String>,
    /// Cloudflare turned requests away ("too many"): after many tests in a row.
    pub limited: bool,
}

#[derive(Default)]
pub struct SpeedTest {
    shared: Arc<Mutex<Progress>>,
    stop: Arc<AtomicBool>,
}

impl SpeedTest {
    pub fn progress(&self) -> Progress {
        self.shared.lock().unwrap().clone()
    }

    pub fn running(&self) -> bool {
        matches!(self.progress().phase, Phase::Ping | Phase::Download | Phase::Upload)
    }

    /// Starts a test (a running one is stopped first).
    pub fn start(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::new(AtomicBool::new(false));
        self.shared = Arc::new(Mutex::new(Progress { phase: Phase::Ping, ..Default::default() }));
        let (shared, stop) = (self.shared.clone(), self.stop.clone());
        {
            let shared = shared.clone();
            std::thread::spawn(move || who(&shared));
        }
        std::thread::spawn(move || run(&shared, &stop));
    }

    /// Stops a running test (what it found so far stays).
    pub fn cancel(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let mut p = self.shared.lock().unwrap();
        if matches!(p.phase, Phase::Ping | Phase::Download | Phase::Upload) {
            p.phase = Phase::Idle;
            p.now_mbps = 0.0;
        }
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(8)).timeout_read(Duration::from_secs(10)).timeout_write(Duration::from_secs(10)).user_agent("Hilal").build()
}

/// The address, the server's city and the company.
fn who(shared: &Mutex<Progress>) {
    let a = agent();
    if let Some(text) = a.get(&format!("{BASE}/cdn-cgi/trace")).call().ok().and_then(|r| r.into_string().ok()) {
        let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(&format!("{k}="))).map(str::to_owned);
        let mut p = shared.lock().unwrap();
        p.ip = field("ip");
        p.server = field("colo").map(|c| city(&c));
    }
    if let Some(j) = a.get("https://ipinfo.io/json").call().ok().and_then(|r| r.into_json::<serde_json::Value>().ok()) {
        if let Some(org) = j["org"].as_str() {
            shared.lock().unwrap().company = Some(company(org));
        }
    }
}

/// A company from its network ("AS8452 TE-AS"): a known name, else the network's own.
fn company(org: &str) -> String {
    let (asn, name) = org.split_once(' ').unwrap_or(("", org));
    match asn {
        "AS8452" => "WE".to_owned(),
        _ => name.trim_end_matches("-AS").trim().to_owned(),
    }
}

/// A Cloudflare data center's city, from its airport code (else the code).
fn city(code: &str) -> String {
    const KNOWN: [(&str, &str); 28] = [
        ("CAI", "Cairo"), ("MRS", "Marseille"), ("FRA", "Frankfurt"), ("AMS", "Amsterdam"), ("LHR", "London"), ("CDG", "Paris"),
        ("MXP", "Milan"), ("FCO", "Rome"), ("PMO", "Palermo"), ("ATH", "Athens"), ("SOF", "Sofia"), ("IST", "Istanbul"),
        ("VIE", "Vienna"), ("MAD", "Madrid"), ("ZRH", "Zurich"), ("WAW", "Warsaw"), ("PRG", "Prague"), ("ARN", "Stockholm"),
        ("JED", "Jeddah"), ("RUH", "Riyadh"), ("DMM", "Dammam"), ("DXB", "Dubai"), ("DOH", "Doha"), ("BAH", "Bahrain"),
        ("KWI", "Kuwait"), ("AMM", "Amman"), ("BEY", "Beirut"), ("MCT", "Muscat"),
    ];
    KNOWN.iter().find(|(c, _)| *c == code).map_or(code.to_owned(), |(_, n)| (*n).to_owned())
}

fn run(shared: &Arc<Mutex<Progress>>, stop: &Arc<AtomicBool>) {
    let set = |f: &dyn Fn(&mut Progress)| f(&mut shared.lock().unwrap());
    // The ping: the round trip as the server sees it (else as timed here).
    let a = agent();
    let mut rtts = Vec::new();
    // (8 s at most: on with what it has, if 3 or more; a dropped line doesn't hold it up.)
    let began = Instant::now();
    for i in 0..12 {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if began.elapsed() > Duration::from_secs(8) && (rtts.len() >= 3 || began.elapsed() > Duration::from_secs(15)) {
            break;
        }
        let t = Instant::now();
        let Ok(resp) = a.get(&format!("{BASE}/__down?bytes=0")).call() else { continue };
        let timing = resp.header("server-timing").unwrap_or("").to_owned();
        let ms = server_rtt(&timing).unwrap_or_else(|| (t.elapsed().as_secs_f32() * 1000.0 - server_time(&timing)).max(1.0));
        let _ = resp.into_string();
        // (The first one opens the connection.)
        if i > 0 {
            rtts.push(ms);
        }
        set(&|p| p.through = (i + 1) as f32 / 12.0);
    }
    if rtts.is_empty() {
        set(&|p| p.phase = Phase::Failed);
        return;
    }
    rtts.sort_by(|a, b| a.total_cmp(b));
    let ping = rtts[rtts.len() / 2];
    let jitter = rtts.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f32>() / (rtts.len() - 1).max(1) as f32;
    set(&|p| {
        p.ping_ms = Some(ping);
        p.jitter_ms = Some(jitter);
        p.phase = Phase::Download;
        p.through = 0.0;
    });
    let down = measure(shared, stop, false);
    if stop.load(Ordering::Relaxed) {
        return;
    }
    set(&|p| {
        p.down_mbps = down;
        p.phase = Phase::Upload;
        p.now_mbps = 0.0;
        p.through = 0.0;
    });
    let up = measure(shared, stop, true);
    if stop.load(Ordering::Relaxed) {
        return;
    }
    set(&|p| {
        p.up_mbps = up;
        p.phase = if p.down_mbps.is_some() || up.is_some() { Phase::Done } else { Phase::Failed };
        p.now_mbps = 0.0;
        p.through = 1.0;
    });
}

/// The round trip from Cloudflare's Server-Timing ("...cfL4;desc="?...&rtt=59614&...""),
/// in ms (it gives microseconds).
fn server_rtt(timing: &str) -> Option<f32> {
    let at = timing.find("&rtt=").map(|i| i + 5).or_else(|| timing.find("?rtt=").map(|i| i + 5))?;
    let digits: String = timing[at..].chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<f32>().ok().map(|us| us / 1000.0)
}

/// The time the server says it took over a request (its Server-Timing "dur"s), in ms: taken
/// off the round trip timed here when it doesn't say the round trip itself.
fn server_time(timing: &str) -> f32 {
    timing.split(['[', ',', ';']).filter_map(|p| p.trim().strip_prefix("dur=")).filter_map(|d| d.parse::<f32>().ok()).sum()
}

/// Counts what passes through it (and gives out when told to stop).
struct Counted<R> {
    inner: R,
    count: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("stopped"));
        }
        let n = self.inner.read(buf)?;
        self.count.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// Downloads (or uploads) with several connections at once for a while, the gauge
/// following; the speed over all but the first seconds, in Mbps.
fn measure(shared: &Arc<Mutex<Progress>>, stop: &Arc<AtomicBool>, up: bool) -> Option<f32> {
    let (streams, length, most) = if up { (4, UP_FOR, UP_MOST) } else { (6, DOWN_FOR, DOWN_MOST) };
    let count = Arc::new(AtomicU64::new(0));
    let done = Arc::new(AtomicBool::new(false));
    // Downloads of 25 MB each; turned away as "too many" (Cloudflare does, after many tests
    // in a row), smaller ones, down to 1 MB; turned away even so, it's noted.
    let chunk = Arc::new(AtomicU64::new(25_000_000));
    let limited = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    let workers: Vec<_> = (0..streams)
        .map(|_| {
            let (count, done, stop, chunk, limited) = (count.clone(), done.clone(), stop.clone(), chunk.clone(), limited.clone());
            std::thread::spawn(move || {
                let a = agent();
                // (What's in flight gives out the moment time's up, or the test is stopped.)
                let quit = done.clone();
                let halt = || done.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed);
                while !halt() {
                    if up {
                        const BODY: usize = 4_000_000;
                        let body = Counted { inner: std::io::repeat(0x5a).take(BODY as u64), count: count.clone(), stop: quit.clone() };
                        if let Err(ureq::Error::Status(429, _)) = a.post(&format!("{BASE}/__up")).set("Content-Type", "application/octet-stream").set("Content-Length", &BODY.to_string()).send(body) {
                            limited.store(true, Ordering::Relaxed);
                            std::thread::sleep(Duration::from_millis(500));
                        }
                        continue;
                    }
                    let size = chunk.load(Ordering::Relaxed);
                    match a.get(&format!("{BASE}/__down?bytes={size}")).call() {
                        Ok(resp) => {
                            let mut from = Counted { inner: resp.into_reader(), count: count.clone(), stop: quit.clone() };
                            let mut buf = vec![0u8; 64 << 10];
                            while !halt() {
                                match from.read(&mut buf) {
                                    Ok(0) | Err(_) => break,
                                    Ok(_) => {}
                                }
                            }
                        }
                        Err(ureq::Error::Status(429, _)) => {
                            let smaller = match size {
                                s if s > 10_000_000 => 10_000_000,
                                s if s > 5_000_000 => 5_000_000,
                                s if s > 2_000_000 => 2_000_000,
                                s if s > 1_000_000 => 1_000_000,
                                _ => 0,
                            };
                            if smaller == 0 {
                                limited.store(true, Ordering::Relaxed);
                                std::thread::sleep(Duration::from_millis(500));
                            } else {
                                let _ = chunk.compare_exchange(size, smaller, Ordering::Relaxed, Ordering::Relaxed);
                            }
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(300)),
                    }
                }
            })
        })
        .collect();
    // The gauge: the speed over the last second, four times a second.
    let mut marks: Vec<(Instant, u64)> = vec![(start, 0)];
    let mut from_ramp: Option<(Instant, u64)> = None;
    while start.elapsed() < length && !stop.load(Ordering::Relaxed) && count.load(Ordering::Relaxed) < most {
        if stop.load(Ordering::Relaxed) {
            done.store(true, Ordering::Relaxed);
        }
        std::thread::sleep(Duration::from_millis(250));
        let now = (Instant::now(), count.load(Ordering::Relaxed));
        marks.push(now);
        if from_ramp.is_none() && start.elapsed() >= RAMP {
            from_ramp = Some(now);
        }
        let back = marks.iter().rev().find(|m| now.0 - m.0 >= Duration::from_millis(1000)).copied().unwrap_or(marks[0]);
        let secs = (now.0 - back.0).as_secs_f32().max(0.001);
        let mbps = (now.1 - back.1) as f32 * 8.0 / secs / 1e6;
        let mut p = shared.lock().unwrap();
        p.now_mbps = mbps;
        p.through = (start.elapsed().as_secs_f32() / length.as_secs_f32()).min(1.0);
    }
    done.store(true, Ordering::Relaxed);
    let end = (Instant::now(), count.load(Ordering::Relaxed));
    drop(workers);
    let (t0, b0) = from_ramp.unwrap_or((start, 0));
    let secs = (end.0 - t0).as_secs_f32();
    let found = (secs > 0.5 && end.1 > b0).then(|| (end.1 - b0) as f32 * 8.0 / secs / 1e6);
    if found.is_none() && limited.load(Ordering::Relaxed) {
        shared.lock().unwrap().limited = true;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_server_timing_and_names() {
        let t = r#"cfSpeedEdge;dur=4, cfSpeedWorker;dur=30,cfL4;desc="?proto=TCP&rtt=59614&min_rtt=59374&rtt_var=16969""#;
        assert_eq!(server_rtt(t), Some(59.614));
        assert_eq!(server_rtt("cfSpeedEdge;dur=4"), None);
        assert_eq!(server_time("cfSpeedEdge;dur=11, cfSpeedWorker;dur=23"), 34.0);
        assert_eq!(company("AS8452 TE-AS"), "WE");
        assert_eq!(company("AS24835 Vodafone Data"), "Vodafone Data");
        assert_eq!(city("MRS"), "Marseille");
        assert_eq!(city("XYZ"), "XYZ");
    }

    /// What one request gets (network). Run with --ignored --nocapture.
    #[test]
    #[ignore]
    fn one_request() {
        for url in [format!("{BASE}/cdn-cgi/trace"), format!("{BASE}/__down?bytes=0"), "https://ipinfo.io/json".to_owned()] {
            match agent().get(&url).call() {
                Ok(r) => println!("{url}: {} {}", r.status(), r.header("server-timing").unwrap_or("")),
                Err(e) => println!("{url}: error {e}"),
            }
        }
    }

    /// A whole test for real (network, some 30 MB or more). Run with --ignored --nocapture.
    #[test]
    #[ignore]
    fn whole_test() {
        let mut s = SpeedTest::default();
        s.start();
        let t0 = Instant::now();
        while s.running() && t0.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(500));
            let p = s.progress();
            println!("{:>5.1}s {:?} now {:.1} Mbps", t0.elapsed().as_secs_f32(), p.phase, p.now_mbps);
        }
        std::thread::sleep(Duration::from_secs(1));
        let p = s.progress();
        println!("{p:?}");
        assert_eq!(p.phase, Phase::Done);
    }
}
