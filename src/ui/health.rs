//! Nova mode's Health page and slide: what the smartwatch measures (see `crate::smartwatch`).
//! The page: the heart rate, large, by a heart beating at its pace, the last hour of it as a
//! line, the blood oxygen and the watch's state. The closed notch: the heart rate (and the
//! oxygen) as one of its slides while fresh. A toast when the oxygen has been measured.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::App;
use crate::gfx::{rgb, white, Align, Color, Rect, WHITE};
use crate::smartwatch::{Event, Kind};

const HEART: Color = rgb(0xff, 0x45, 0x5a);
const OXYGEN: Color = rgb(0x5a, 0xc8, 0xfa);
/// Segoe's filled heart.
const HEART_GLYPH: char = '\u{EB52}';
/// How long a heart rate counts as now, and the oxygen as recent.
const FRESH: Duration = Duration::from_secs(15 * 60);
const OXYGEN_FRESH: Duration = Duration::from_secs(12 * 3600);
/// The line's span.
const HOUR: Duration = Duration::from_secs(3600);

#[derive(Default)]
pub struct Health {
    /// The watch's name, while it's connected.
    pub watch: Option<String>,
    pub hr: Option<(u8, Instant)>,
    /// The heart rates of the last hour.
    pub log: VecDeque<(Instant, u8)>,
    pub oxygen: Option<(u8, Instant)>,
    /// What it's measuring now.
    pub measuring: Option<(Kind, Instant)>,
}

/// How long ago, in a few words.
fn ago(t: Instant) -> String {
    let s = t.elapsed().as_secs();
    match s {
        0..=59 => "just now".to_owned(),
        60..=3599 => format!("{} min ago", s / 60),
        _ => format!("{} h ago", s / 3600),
    }
}

impl App {
    /// Listens to the watch while Nova and its switch are on; takes in what it said.
    pub(super) fn tick_health(&mut self) {
        let want = self.nova() && self.store.features.smartwatch;
        if want && self.watch.is_none() {
            self.watch = Some(crate::smartwatch::start());
        } else if !want && self.watch.is_some() {
            self.watch = None;
            self.health.watch = None;
            self.health.measuring = None;
        }
        let Some(w) = &self.watch else { return };
        let said: Vec<Event> = w.events.try_iter().collect();
        for e in said {
            match e {
                Event::Connected(name) => {
                    self.health.watch = Some(name);
                    if !self.store.watch_seen {
                        self.store.watch_seen = true;
                        self.store.save();
                    }
                }
                Event::Lost => {
                    self.health.watch = None;
                    self.health.measuring = None;
                }
                Event::Measuring(k) => self.health.measuring = Some((k, Instant::now())),
                Event::Reading(Kind::HeartRate, v) => {
                    let now = Instant::now();
                    self.health.hr = Some((v, now));
                    self.health.log.push_back((now, v));
                    while self.health.log.front().is_some_and(|(t, _)| t.elapsed() > HOUR) {
                        self.health.log.pop_front();
                    }
                    if self.health.measuring.is_some_and(|(k, _)| k == Kind::HeartRate) {
                        self.health.measuring = None;
                    }
                }
                Event::Reading(Kind::Oxygen, v) => {
                    self.health.oxygen = Some((v, Instant::now()));
                    self.health.measuring = None;
                    self.toast(HEART_GLYPH, OXYGEN, "Blood oxygen", format!("{v}%"), Some(v as f32 / 100.0), 3500);
                }
                Event::Reading(Kind::Other(code), v) => {
                    super::trace(&format!("[watch] reading {code:02X}: {v} (not known yet)"));
                    self.health.measuring = None;
                }
            }
            self.closed_sig.clear();
        }
    }

    /// The heart rate, while fresh.
    pub(super) fn heart_now(&self) -> Option<u8> {
        self.health.hr.filter(|(_, t)| t.elapsed() < FRESH).map(|(v, _)| v)
    }

    fn oxygen_now(&self) -> Option<(u8, Instant)> {
        self.health.oxygen.filter(|(_, t)| t.elapsed() < OXYGEN_FRESH)
    }

    /// The closed notch's heart-rate slide (between `l` and `r`).
    pub(super) fn health_slide(&self, l: f32, r: f32, cy: f32) {
        let g = &self.gfx;
        let Some(hr) = self.heart_now() else { return };
        g.icon(HEART_GLYPH, l + 6.0, cy + 0.5, 12.0, HEART);
        let v = hr.to_string();
        let vw = g.measure_display(&v, 13.5, 700);
        g.display(&v, l + 18.0, cy, vw + 2.0, 13.5, 700, WHITE, Align::Start);
        g.text("bpm", l + 21.0 + vw, cy + 1.0, 30.0, 10.5, 500, white(0.5), Align::Start);
        if let Some((o, _)) = self.oxygen_now() {
            let t = format!("{o}%");
            let tw = g.measure_display(&t, 12.5, 700);
            g.display(&t, r - tw, cy, tw + 2.0, 12.5, 700, OXYGEN, Align::Start);
            g.text("SpO\u{2082}", r - tw - 34.0, cy + 1.0, 32.0, 10.5, 500, white(0.5), Align::End);
        } else if let Some((_, t)) = self.health.hr {
            let a = ago(t);
            let aw = g.measure(&a, 10.5, 500) + 2.0;
            g.text(&a, r - aw, cy + 1.0, aw, 10.5, 500, white(0.5), Align::Start);
        }
    }

    pub(super) fn health_page(&self) {
        let g = &self.gfx;
        self.header("Health", None);
        // The heart rate, by a heart beating at its pace.
        let (hx, hy) = (66.0, 76.0);
        let measuring_hr = self.health.measuring.is_some_and(|(k, t)| k == Kind::HeartRate && t.elapsed() < Duration::from_secs(90));
        match self.health.hr {
            Some((hr, t)) => {
                let period = 60.0 / hr.max(30) as f32;
                let phase = (self.t0.elapsed().as_secs_f32() % period) / period;
                let beat = (-phase * 9.0).exp();
                let fresh = t.elapsed() < FRESH;
                g.radial(hx, hy, 26.0, 26.0, [HEART[0], HEART[1], HEART[2], if fresh { 0.10 + 0.18 * beat } else { 0.06 }]);
                g.icon(HEART_GLYPH, hx, hy + 1.0, 26.0 * (1.0 + if fresh { 0.14 * beat } else { 0.0 }), if fresh { HEART } else { white(0.35) });
                let v = hr.to_string();
                let vw = g.measure_display(&v, 32.0, 700);
                g.display(&v, 94.0, hy - 2.0, vw + 2.0, 32.0, 700, if fresh { WHITE } else { white(0.5) }, Align::Start);
                g.text("bpm", 97.0 + vw, hy + 6.0, 40.0, 11.0, 600, white(0.5), Align::Start);
                // (The watch measures again and again: when it's at it, said alongside.)
                let note = format!("Updated {}{}", ago(t), if measuring_hr { " \u{00b7} measuring" } else { "" });
                g.text(&note, 44.0, 108.0, 150.0, 9.5, 500, white(0.5), Align::Start);
            }
            None => {
                g.icon(HEART_GLYPH, hx, hy + 1.0, 26.0, white(0.25));
                g.display("\u{2014}", 94.0, hy - 2.0, 40.0, 32.0, 700, white(0.3), Align::Start);
                let note = if self.health.watch.is_some() { if measuring_hr { "Measuring\u{2026}" } else { "Waiting for a reading\u{2026}" } } else { "Wear your watch near the PC" };
                g.text(note, 44.0, 108.0, 150.0, 9.5, 500, white(0.5), Align::Start);
            }
        }
        // The last hour, as a line.
        let plot = Rect::new(214.0, 44.0, 162.0, 40.0);
        g.text("Last hour", plot.x, 36.0, 80.0, 9.0, 600, white(0.45), Align::Start);
        let pts: Vec<(Duration, u8)> = self.health.log.iter().map(|(t, v)| (t.elapsed(), *v)).filter(|(a, _)| *a <= HOUR).collect();
        g.fill_rrect(plot.grow(4.0), 8.0, white(0.04));
        if pts.len() >= 2 {
            let lo = pts.iter().map(|p| p.1).min().unwrap_or(60) as f32 - 4.0;
            let hi = pts.iter().map(|p| p.1).max().unwrap_or(100) as f32 + 4.0;
            let at = |(a, v): (Duration, u8)| (plot.x + plot.w * (1.0 - a.as_secs_f32() / HOUR.as_secs_f32()), plot.y + plot.h * (1.0 - (v as f32 - lo) / (hi - lo)));
            for w in pts.windows(2) {
                let (a, b) = (at(w[0]), at(w[1]));
                g.line(a.0, a.1, b.0, b.1, 1.8, [HEART[0], HEART[1], HEART[2], 0.9]);
            }
            let last = at(*pts.last().unwrap());
            g.fill_circle(last.0, last.1, 3.0, HEART);
            g.text(&format!("{}\u{2013}{}", lo as i32 + 4, hi as i32 - 4), plot.x + plot.w - 60.0, 36.0, 60.0, 9.0, 500, white(0.4), Align::End);
        } else {
            g.text("Building up\u{2026}", plot.x, plot.y + plot.h / 2.0, plot.w, 9.5, 500, white(0.35), Align::Center);
        }
        // The blood oxygen.
        let oy = 103.0;
        g.fill_circle(222.0, oy, 8.0, [OXYGEN[0], OXYGEN[1], OXYGEN[2], 0.18]);
        g.text("O\u{2082}", 214.0, oy, 16.0, 8.5, 700, OXYGEN, Align::Center);
        g.text("Blood oxygen", 236.0, oy, 90.0, 10.5, 500, white(0.65), Align::Start);
        let measuring_o2 = self.health.measuring.is_some_and(|(k, t)| k == Kind::Oxygen && t.elapsed() < Duration::from_secs(90));
        let (val, tone) = match (measuring_o2, self.health.oxygen) {
            (true, _) => ("\u{2026}".to_owned(), OXYGEN),
            (false, Some((o, _))) => (format!("{o}%"), WHITE),
            (false, None) => ("\u{2014}".to_owned(), white(0.3)),
        };
        let vw = g.measure_display(&val, 14.0, 700) + 2.0;
        g.display(&val, 376.0 - vw, oy, vw, 14.0, 700, tone, Align::Start);
        // The watch: a green dot and its name (without the code after it) while connected.
        let state = match &self.health.watch {
            Some(name) => {
                g.fill_circle(217.0, 121.0, 3.0, rgb(0x30, 0xd1, 0x58));
                name.split('_').next().unwrap_or(name).to_owned()
            }
            None => "Looking for your watch\u{2026}".to_owned(),
        };
        let x = if self.health.watch.is_some() { 224.0 } else { 214.0 };
        let o2_when = self.health.oxygen.map(|(_, t)| format!("measured {}", ago(t))).unwrap_or_default();
        g.text(&state, x, 121.0, 376.0 - x - g.measure(&o2_when, 9.0, 500) - 6.0, 9.0, 500, white(0.45), Align::Start);
        if !o2_when.is_empty() {
            let w = g.measure(&o2_when, 9.0, 500) + 2.0;
            g.text(&o2_when, 376.0 - w, 121.0, w, 9.0, 500, white(0.4), Align::Start);
        }
    }
}
