//! Nova mode's Speed Test page: a gauge (the whole of it the button) and what the test found,
//! the ping, the download and upload speeds, and who the connection is with. The measuring
//! is in `crate::speedtest`.

use super::{Action, App, Page, AMBER};
use crate::gfx::{rgb, white, Align, Color, Rect, WHITE};
use crate::speedtest::Phase;

const DOWN: Color = rgb(0x3d, 0xd6, 0xf5);
const UP: Color = rgb(0xb3, 0x80, 0xff);
/// The gauge's marks, evenly spaced along its arc (as speed tests do).
const MARKS: [f32; 9] = [0.0, 5.0, 10.0, 50.0, 100.0, 250.0, 500.0, 750.0, 1000.0];
/// The arc: from 8 o'clock round to 4 (degrees clockwise from 12).
const FROM: f32 = 240.0;
const SWEEP: f32 = 240.0;

/// Where a speed falls on the gauge (0 to 1).
fn on_gauge(mbps: f32) -> f32 {
    let v = mbps.clamp(0.0, MARKS[8]);
    let i = MARKS.windows(2).position(|w| v < w[1]).unwrap_or(7);
    (i as f32 + (v - MARKS[i]) / (MARKS[i + 1] - MARKS[i])) / 8.0
}

/// A speed as read: 2 decimals under 10, 1 under 100, else none.
fn mbps_text(v: f32) -> String {
    if v < 10.0 {
        format!("{v:.2}")
    } else if v < 100.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.0}")
    }
}

impl App {
    pub(super) fn speed_page(&self) {
        let g = &self.gfx;
        self.header("Speed ", Some(("Test", DOWN)));
        let p = self.speed.progress();
        let running = matches!(p.phase, Phase::Ping | Phase::Download | Phase::Upload);

        // The gauge, easing toward the speed now (or the download's, when done).
        let (cx, cy, r) = (104.0, 90.0, 42.0);
        let target = match p.phase {
            Phase::Download | Phase::Upload => p.now_mbps,
            Phase::Done => p.down_mbps.unwrap_or(0.0),
            _ => 0.0,
        };
        let dt = self.last_draw.get().elapsed().as_secs_f32().min(0.1);
        // (Each of the download and the upload starts from nothing.)
        if self.speed_phase.replace(p.phase) != p.phase && matches!(p.phase, Phase::Download | Phase::Upload) {
            self.speed_shown.set(0.0);
        }
        let shown = self.speed_shown.get();
        let shown = shown + (target - shown) * (1.0 - (-dt * 6.0).exp());
        self.speed_shown.set(shown);
        let tone = if p.phase == Phase::Upload { UP } else { DOWN };
        let zone = Rect::centered(cx, cy, r * 2.0 + 12.0, r * 2.0 + 12.0);
        let lit = self.hovered(zone);
        g.radial(cx, cy, r + 14.0, r + 14.0, [tone[0], tone[1], tone[2], if lit { 0.16 } else { 0.08 }]);
        g.arc(cx, cy, r, FROM, SWEEP, 7.0, white(0.10));
        let f = on_gauge(shown);
        if f > 0.002 {
            g.arc(cx, cy, r, FROM, SWEEP * f, 7.0, tone);
            // Its tip, brighter.
            let a = (FROM + SWEEP * f).to_radians();
            g.fill_circle(cx + r * a.sin(), cy - r * a.cos(), 4.5, WHITE);
        }
        for (i, m) in MARKS.iter().enumerate() {
            let a = (FROM + SWEEP * i as f32 / 8.0).to_radians();
            let (x, y) = (cx + (r + 12.0) * a.sin(), cy - (r + 12.0) * a.cos());
            let reached = running && f * 8.0 >= i as f32 - 0.01;
            g.text(&format!("{m}"), x - 14.0, y, 28.0, 7.5, 600, white(if reached { 0.75 } else { 0.35 }), Align::Center);
        }
        // Its middle: the button's word, or the speed and its unit; in the gap below the arc,
        // what a press does.
        let again = "\u{21bb} Test again";
        let (big, small, below): (String, &str, &str) = match p.phase {
            Phase::Idle if p.down_mbps.is_none() => ("GO".to_owned(), "", "Tap to start"),
            Phase::Idle => (p.down_mbps.map_or("GO".to_owned(), mbps_text), "Mbps", again),
            Phase::Ping => ("\u{2026}".to_owned(), "Ping", ""),
            Phase::Download => (mbps_text(shown), "Mbps \u{2193}", ""),
            Phase::Upload => (mbps_text(shown), "Mbps \u{2191}", ""),
            // (Cloudflare turning tests away, after many in a row.)
            Phase::Done | Phase::Failed if p.limited && p.down_mbps.is_none() => ("\u{2014}".to_owned(), "Too many tests", "Wait a minute"),
            Phase::Done => match p.down_mbps {
                Some(v) => (mbps_text(v), "Mbps \u{2193}", again),
                None => ("\u{2014}".to_owned(), "No download", again),
            },
            Phase::Failed => ("\u{2014}".to_owned(), "No connection", "Tap to retry"),
        };
        let go = big == "GO";
        g.display(&big, cx - 40.0, cy - 2.0, 80.0, if go { 20.0 } else { 21.0 }, 700, if go { DOWN } else { WHITE }, Align::Center);
        if !small.is_empty() {
            g.text(small, cx - 40.0, cy + 17.0, 80.0, 8.5, 500, white(0.5), Align::Center);
        }
        if !below.is_empty() {
            g.text(below, cx - 40.0, cy + 33.0, 80.0, 8.5, 600, if lit { WHITE } else { white(0.6) }, Align::Center);
        }
        self.hit(zone, Action::SpeedGo);

        // What it found.
        let x0 = 176.0;
        let right = 376.0;
        let rows: [(char, &str, Color, Option<String>, &str, bool); 3] = [
            ('\u{E916}', "Ping", AMBER, p.ping_ms.map(|v| format!("{v:.0}")), "ms", p.phase == Phase::Ping),
            ('\u{E896}', "Download", DOWN, if p.phase == Phase::Download { Some(mbps_text(p.now_mbps)) } else { p.down_mbps.map(mbps_text) }, "Mbps", p.phase == Phase::Download),
            ('\u{E898}', "Upload", UP, if p.phase == Phase::Upload { Some(mbps_text(p.now_mbps)) } else { p.up_mbps.map(mbps_text) }, "Mbps", p.phase == Phase::Upload),
        ];
        for (k, (icon, label, c, value, unit, now)) in rows.iter().enumerate() {
            let y = 47.0 + k as f32 * 23.0;
            if *now {
                g.fill_rrect(Rect::new(x0 - 6.0, y - 10.0, right - x0 + 12.0, 20.0), 8.0, [c[0], c[1], c[2], 0.12]);
            }
            g.fill_circle(x0 + 7.0, y, 8.0, [c[0], c[1], c[2], 0.18]);
            g.icon(*icon, x0 + 7.0, y + 0.5, 9.0, *c);
            g.text(label, x0 + 21.0, y, 80.0, 10.5, 500, white(0.65), Align::Start);
            let uw = g.measure(unit, 9.0, 500) + 2.0;
            g.text(unit, right - uw, y + 1.0, uw, 9.0, 500, white(0.45), Align::Start);
            let v = value.clone().unwrap_or_else(|| "\u{2014}".to_owned());
            let vw = g.measure_display(&v, 14.0, 700) + 2.0;
            g.display(&v, right - uw - 4.0 - vw, y, vw, 14.0, 700, if *now { *c } else if value.is_some() { WHITE } else { white(0.3) }, Align::Start);
        }
        // Who it's with.
        let who = match (&p.company, &p.ip) {
            (Some(c), Some(ip)) => format!("{c} \u{00b7} {ip}"),
            (None, Some(ip)) => ip.clone(),
            (Some(c), None) => c.clone(),
            (None, None) => if p.phase == Phase::Idle && p.down_mbps.is_none() { "Measured with Cloudflare".to_owned() } else { String::new() },
        };
        g.text(&who, x0, 118.0, 120.0, 9.5, 500, white(0.5), Align::Start);
        if let Some(s) = &p.server {
            let t = format!("Server: {s}");
            let w = g.measure(&t, 9.5, 500) + 2.0;
            g.text(&t, right - w, 118.0, w, 9.5, 500, white(0.5), Align::Start);
        }
    }

    /// HILAL_SPEED_TEST: the page shown and a test started, 5 s after start; HILAL_PAGE=<name>:
    /// that page shown then (for testing).
    pub(super) fn speed_test_hook(&mut self) {
        static PAGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if let Some(name) = std::env::var_os("HILAL_PAGE") {
            if self.started_at.elapsed().as_secs() >= 5 && !PAGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                if let Some(p) = super::NOVA_PAGES.iter().find(|p| p.name() == name.to_string_lossy()) {
                    self.page = *p;
                }
            }
        }
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if std::env::var_os("HILAL_SPEED_TEST").is_some() && self.started_at.elapsed().as_secs() >= 5 && !DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
            self.page = Page::Speed;
            self.speed.start();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::on_gauge;

    #[test]
    fn gauge_marks() {
        assert_eq!(on_gauge(0.0), 0.0);
        assert!((on_gauge(10.0) - 2.0 / 8.0).abs() < 1e-6);
        assert!((on_gauge(30.0) - 2.5 / 8.0).abs() < 1e-6);
        assert_eq!(on_gauge(5000.0), 1.0);
    }
}
