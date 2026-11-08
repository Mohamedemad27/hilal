//! Everything the user creates, saved as one JSON file in %APPDATA%\Hilal.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::win;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Task {
    pub text: String,
    pub done: bool,
    /// "HH:MM-HH:MM", "HH:MM", or empty.
    pub time: String,
    /// Day ("YYYY-MM-DD") the due reminder last fired, so it fires once a day.
    pub alerted: String,
}

impl Task {
    /// Start time in minutes after midnight, when one was given.
    pub fn start_min(&self) -> Option<u32> {
        let (h, m) = self.time.get(..5)?.split_once(':')?;
        let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
        (h < 24 && m < 60).then_some(h * 60 + m)
    }
}

/// Not set yet (older saves stored whole hours in `from_h`/`to_h`).
const UNSET: u32 = u32::MAX;
/// One reminder per quarter hour inside the reminder hours.
const SLOT_SECS: u32 = 15 * 60;
/// "Snooze" asks again this much later.
pub const SNOOZE_SECS: u64 = 10 * 60;

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Water {
    pub enabled: bool,
    pub bottle_ml: u32,
    pub goal_ml: u32,
    /// Reminder hours, minutes after midnight (30-minute steps, at least an hour long).
    pub from_min: u32,
    pub to_min: u32,
    pub day: String,
    pub drunk_ml: u32,
    /// Today's drinks as (hour, ml), for the chart.
    pub sips: Vec<(u32, u32)>,
    /// What's left in the bottle; an empty bottle asks for a refill first.
    pub in_bottle_ml: u32,
    /// The last reminder slot today that was shown or skipped (-1: none yet).
    pub handled_slot: i32,
    /// When a snoozed reminder comes back (unix secs; 0 = not snoozed).
    pub snooze_until: u64,
    // Older saves.
    #[serde(skip_serializing)]
    pub from_h: u32,
    #[serde(skip_serializing)]
    pub to_h: u32,
}

impl Default for Water {
    fn default() -> Self {
        Self {
            enabled: true,
            bottle_ml: 500,
            goal_ml: 2000,
            from_min: UNSET,
            to_min: UNSET,
            day: String::new(),
            drunk_ml: 0,
            sips: Vec::new(),
            in_bottle_ml: 500,
            handled_slot: -1,
            snooze_until: 0,
            from_h: 8,
            to_h: 22,
        }
    }
}

/// What a due reminder asks for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ask {
    /// The bottle is (probably) empty.
    Refill,
    Drink,
}

impl Water {
    /// Fills in fields older saves didn't have.
    pub fn migrate(&mut self) {
        if self.from_min == UNSET || self.to_min == UNSET {
            self.from_min = self.from_h % 24 * 60;
            self.to_min = self.to_h % 24 * 60;
        }
        if self.window_mins() < 60 {
            self.to_min = (self.from_min + 60) % 1440;
        }
        self.bottle_ml = self.bottle_ml.clamp(250, 3000);
        self.in_bottle_ml = self.in_bottle_ml.min(self.bottle_ml);
    }

    /// Starts a new day's count when the date changes.
    pub fn roll_day(&mut self) -> bool {
        let today = win::today();
        if self.day == today {
            return false;
        }
        self.day = today;
        self.drunk_ml = 0;
        self.sips.clear();
        self.handled_slot = -1;
        self.snooze_until = 0;
        self.skip_past();
        true
    }

    /// Length of the reminder hours in minutes (a window may run past midnight).
    pub fn window_mins(&self) -> u32 {
        match (self.to_min + 1440 - self.from_min) % 1440 {
            0 => 1440,
            m => m,
        }
    }

    /// Reminders a day: one per quarter hour in the window.
    pub fn reminders(&self) -> u32 {
        (self.window_mins() * 60 / SLOT_SECS).max(1)
    }

    /// How much each reminder (and each "Drink") stands for, rounded to 10 ml.
    pub fn per_ml(&self) -> u32 {
        ((self.goal_ml / self.reminders() + 5) / 10 * 10).max(10)
    }

    /// Bottle refills needed to reach the goal.
    pub fn refills(&self) -> u32 {
        (self.goal_ml / self.bottle_ml.max(1)).saturating_sub(1)
    }

    /// Seconds since the window opened at `sod` (seconds of day), if it's open then.
    fn into_window_at(&self, sod: u32) -> Option<u32> {
        let into = (sod + 86_400 - self.from_min * 60) % 86_400;
        (into < self.window_mins() * 60).then_some(into)
    }

    /// The latest slot whose time has come by `sod` (reminders fall mid-slot: :07:30, :22:30, ...).
    fn slot_at(&self, sod: u32) -> Option<i32> {
        let into = self.into_window_at(sod)?;
        (into >= SLOT_SECS / 2).then(|| ((into - SLOT_SECS / 2) / SLOT_SECS) as i32)
    }

    fn current_slot(&self) -> Option<i32> {
        self.slot_at(win::seconds_of_day())
    }

    /// Slots already past (e.g. after changing the hours) don't fire.
    pub fn skip_past(&mut self) {
        self.handled_slot = self.current_slot().unwrap_or(-1);
    }

    fn quiet(&self) -> bool {
        !self.enabled || self.drunk_ml >= self.goal_ml
    }

    /// A reminder that should show now, and marks it shown. A snoozed one comes back
    /// once its snooze is over; otherwise each slot fires once.
    pub fn take_due(&mut self) -> Option<Ask> {
        if self.quiet() {
            return None;
        }
        if self.snooze_until > 0 {
            if now_secs() < self.snooze_until {
                return None;
            }
            self.snooze_until = 0;
            self.handled_slot = self.handled_slot.max(self.current_slot().unwrap_or(-1));
            return Some(self.ask());
        }
        let slot = self.current_slot()?;
        if slot <= self.handled_slot {
            return None;
        }
        self.handled_slot = slot;
        Some(self.ask())
    }

    /// Refill first when the bottle can't cover one reminder's worth.
    pub fn ask(&self) -> Ask {
        if self.in_bottle_ml < self.per_ml().min(self.bottle_ml) { Ask::Refill } else { Ask::Drink }
    }

    pub fn snooze(&mut self) {
        self.snooze_until = now_secs() + SNOOZE_SECS;
    }

    pub fn refill(&mut self) {
        self.in_bottle_ml = self.bottle_ml;
    }

    /// One reminder's worth, from the bottle.
    pub fn drink(&mut self) {
        let ml = self.per_ml();
        self.drunk_ml += ml;
        self.in_bottle_ml = self.in_bottle_ml.saturating_sub(ml);
        self.sips.push((win::hour() as u32, ml));
    }

    pub fn reset(&mut self) {
        self.drunk_ml = 0;
        self.sips.clear();
        self.in_bottle_ml = self.bottle_ml;
        self.snooze_until = 0;
        self.skip_past();
    }

    /// Moves the reminder hours by `mins`, keeping their length.
    pub fn shift_start(&mut self, mins: i32) {
        let len = self.window_mins();
        self.from_min = (self.from_min as i32 + 1440 + mins) as u32 % 1440;
        self.to_min = (self.from_min + len) % 1440;
        self.skip_past();
    }

    /// Moves the end of the reminder hours; the window stays at least an hour long.
    pub fn shift_end(&mut self, mins: i32) {
        let len = (self.window_mins() as i32 + mins).clamp(60, 1440) as u32;
        self.to_min = (self.from_min + len) % 1440;
        self.skip_past();
    }

    /// Local time of the next reminder, e.g. "5:22 PM" (None when off or done).
    pub fn next_reminder(&self) -> Option<String> {
        if self.quiet() {
            return None;
        }
        let at = if self.snooze_until > 0 {
            let left = self.snooze_until.saturating_sub(now_secs()) as u32;
            (win::seconds_of_day() + left) % 86_400
        } else {
            let next = (self.handled_slot.max(self.current_slot().unwrap_or(-1)) + 1) as u32;
            let next = if next < self.reminders() && self.into_window_at(win::seconds_of_day()).is_some() { next } else { 0 };
            (self.from_min * 60 + next * SLOT_SECS + SLOT_SECS / 2) % 86_400
        };
        Some(win::hm_text((at / 3600) as u16, (at / 60 % 60) as u16))
    }

    /// Hours to chart: the ones the reminder window touches.
    pub fn chart_hours(&self) -> Vec<u32> {
        let first = self.from_min / 60;
        let count = (self.from_min % 60 + self.window_mins()).div_ceil(60).clamp(1, 24);
        (0..count).map(|i| (first + i) % 24).collect()
    }

    pub fn ml_in_hour(&self, hour: u32) -> u32 {
        self.sips.iter().filter(|(h, _)| *h == hour).map(|(_, ml)| ml).sum()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Closed notch becomes a thin line, for laptops with a thick top bezel.
    pub minimal: bool,
    /// Liquid Glass (blurred desktop behind the notch) instead of solid black.
    pub glass: bool,
    /// The FPS overlay is pinned on screen, and where (top-left, physical px).
    pub overlay: bool,
    pub overlay_pos: Option<(i32, i32)>,
    /// Step the notch aside while a full-screen app is in front.
    pub hide_in_fullscreen: bool,
    /// Shrink the closed notch to a thin line while a maximized window (a browser full
    /// of tabs, say) is in front, so it doesn't cover what's at the top of it.
    pub shrink_over_maximized: bool,
    /// Or hide it altogether there (as in full screen).
    pub hide_over_maximized: bool,
    /// Where the notch is (moved Nova Island's way, by dragging it): the top-center of the
    /// closed notch in screen pixels (None: the top center of the main screen), or in
    /// vertical mode the middle of its side.
    pub anchor: Option<(i32, i32)>,
    /// Hanging from the top edge (where it docks when dropped near it), else floating.
    pub docked: bool,
    /// Standing on the left or right edge of the screen instead.
    pub vertical: bool,
    pub side_left: bool,
    /// Nova Island's features on (its prayer methods, reminders, moving the notch, the
    /// shortcut, ...); off, Hilal is as it was before them ("Classic").
    pub nova: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { minimal: false, glass: true, overlay: false, overlay_pos: None, hide_in_fullscreen: true, shrink_over_maximized: true, hide_over_maximized: false, anchor: None, docked: true, vertical: false, side_left: false, nova: true }
    }
}

/// The prayer times page: which city (an index into `prayer::CITIES`), whether each
/// prayer time shows an alert, and the last one that did (yyyymmdd, prayer index).
#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Prayer {
    pub city: usize,
    pub alerts: bool,
    pub alerted: (u32, usize),
    /// The last heads-up shown before a prayer (yyyymmdd, prayer index).
    pub headsup: (u32, usize),
    /// Where "Auto" found this PC, and when.
    pub auto: Option<AutoPlace>,
    /// Days to move the Hijri date by (-2 to 2), for a local moon sighting.
    pub hijri_adjust: i32,
    /// Asr by the Hanafi shadow rule (twice the length).
    pub hanafi: bool,
}

impl Default for Prayer {
    fn default() -> Self {
        Self { city: 0, alerts: true, alerted: (0, 0), headsup: (0, 0), auto: None, hijri_adjust: 0, hanafi: false }
    }
}

/// The dhikr, du'a and Qur'an reminders (as Nova Island has them): on or off, every how
/// many minutes, for how many seconds, which kinds, and quiet hours (minutes after
/// midnight; they may wrap past it). The texts come from a shuffled bag, so none repeats
/// before every one has been shown.
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Reminders {
    pub on: bool,
    pub minutes: u32,
    pub seconds: u32,
    pub ayah: bool,
    pub dhikr: bool,
    pub dua: bool,
    pub quiet_hours: bool,
    pub quiet_from: u32,
    pub quiet_to: u32,
    /// What's left in the bag (indexes into `REMINDERS`), and the last one shown.
    pub bag: Vec<usize>,
    pub last: Option<usize>,
}

impl Default for Reminders {
    fn default() -> Self {
        Self {
            on: true,
            minutes: 5,
            seconds: 30,
            ayah: true,
            dhikr: true,
            dua: true,
            quiet_hours: false,
            quiet_from: 23 * 60,
            quiet_to: 7 * 60,
            bag: Vec::new(),
            last: None,
        }
    }
}

/// The steps the interval and the time on screen can take (Nova's).
pub const REMIND_EVERY: [u32; 14] = [1, 2, 3, 5, 10, 15, 20, 30, 45, 60, 90, 120, 180, 240];
pub const REMIND_FOR: [u32; 10] = [10, 15, 20, 30, 45, 60, 90, 120, 180, 300];

impl Reminders {
    /// Within the quiet hours, when they're on.
    pub fn quiet_now(&self) -> bool {
        let m = crate::win::seconds_of_day() / 60;
        let (from, to) = (self.quiet_from, self.quiet_to);
        self.quiet_hours && if from <= to { m >= from && m < to } else { m >= from || m < to }
    }

    /// The next one to show (an index into `REMINDERS`), out of the shuffled bag of the
    /// kinds that are on (all of them, if none is).
    pub fn draw(&mut self) -> usize {
        use crate::reminders_data::REMINDERS;
        // HILAL_REMINDER_TEST=<index> shows that one (for testing).
        if let Some(i) = std::env::var("HILAL_REMINDER_TEST").ok().and_then(|v| v.parse::<usize>().ok()).filter(|&i| i < REMINDERS.len()) {
            return i;
        }
        let kinds = [self.ayah, self.dhikr, self.dua];
        let mut pool: Vec<usize> = (0..REMINDERS.len()).filter(|&i| kinds[REMINDERS[i].kind as usize]).collect();
        if pool.is_empty() {
            pool = (0..REMINDERS.len()).collect();
        }
        self.bag.retain(|i| pool.contains(i));
        if self.bag.is_empty() {
            shuffle(&mut pool);
            if pool.len() > 1 && Some(pool[0]) == self.last {
                pool.rotate_left(1);
            }
            self.bag = pool;
        }
        let next = self.bag.remove(0);
        self.last = Some(next);
        next
    }
}

/// Shuffles in place (Fisher-Yates, seeded from the clock: good enough to vary the order).
fn shuffle(v: &mut [usize]) {
    let mut x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0x9e37_79b9, |d| d.as_nanos() as u64) | 1;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
}

/// A place found from the PC's internet address, on the day `day` (yyyymmdd).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AutoPlace {
    pub city: String,
    pub lat: f64,
    pub lon: f64,
    pub country: String,
    /// IANA time zone ("Asia/Riyadh"); empty (older saves) means the PC's own.
    #[serde(default)]
    pub tz: String,
    pub day: u32,
}

/// Nova Island's switches for what its toasts and the System page show (Nova mode).
#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Features {
    pub hud_volume: bool,
    pub hud_brightness: bool,
    pub battery: bool,
    pub kbd_toast: bool,
    pub caps_toast: bool,
    pub net_toasts: bool,
    pub privacy_dots: bool,
    pub screenshot_toast: bool,
    pub shot_auto_shelf: bool,
    pub shot_shelf_minutes: u32,
    pub smart_clipboard: bool,
    pub clipboard_history: bool,
    /// Pages switched off (by name: "music", "pomo", ...).
    pub hidden_pages: Vec<String>,
    /// The closed notch's slides, and a new song's card.
    pub slide_clock: bool,
    pub slide_stats: bool,
    pub slide_prayer: bool,
    pub track_peek: bool,
    /// Upcoming meetings from a private iCal link (kept here only, never logged).
    pub meetings: bool,
    pub calendar_url: String,
    /// Browser downloads seen in the Downloads folder, and their toasts.
    pub folder_downloads: bool,
    pub dl_toasts: bool,
    /// The companion.
    pub welcome_back: bool,
    pub morning_brief: bool,
    pub wellbeing: bool,
    pub celebrate: bool,
    pub nova_eyes: bool,
    pub nova_prayer: bool,
    pub nova_focus: bool,
    /// The notch's theme ("original": Hilal's own look).
    pub theme: String,
    /// Performance: no animations, the glass refreshed only while open, and both (with the
    /// glass off) on their own while the battery is low.
    pub no_animations: bool,
    pub glass_freeze: bool,
    pub battery_saver: bool,
    pub battery_saver_at: u32,
    /// In a Chromium browser, the notch in the right third of its address bar.
    pub addr_island: bool,
    /// Updates from GitHub, and news from Hilal's repository.
    pub auto_update: bool,
    pub news: bool,
    /// The heart rate and blood oxygen from a smartwatch nearby (an oraimo watch).
    pub smartwatch: bool,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            hud_volume: true,
            hud_brightness: true,
            battery: true,
            kbd_toast: true,
            caps_toast: true,
            net_toasts: true,
            privacy_dots: true,
            screenshot_toast: true,
            shot_auto_shelf: true,
            shot_shelf_minutes: 20,
            smart_clipboard: true,
            clipboard_history: true,
            hidden_pages: Vec::new(),
            slide_clock: true,
            slide_stats: true,
            slide_prayer: true,
            track_peek: true,
            meetings: true,
            calendar_url: String::new(),
            folder_downloads: true,
            dl_toasts: true,
            welcome_back: true,
            morning_brief: true,
            wellbeing: true,
            celebrate: true,
            nova_eyes: true,
            nova_prayer: true,
            nova_focus: true,
            theme: "original".to_owned(),
            no_animations: false,
            glass_freeze: false,
            battery_saver: false,
            battery_saver_at: 20,
            addr_island: true,
            auto_update: true,
            news: true,
            smartwatch: true,
        }
    }
}

/// How long a screenshot stays on the Shelf by itself (Nova's steps, minutes).
pub const SHOT_SHELF: [u32; 9] = [5, 10, 20, 30, 60, 120, 240, 480, 1440];

fn radio_volume() -> f64 {
    0.8
}

/// Seconds since 1970.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Store {
    pub tasks: Vec<Task>,
    pub water: Water,
    pub reminders: Reminders,
    pub prayer: Prayer,
    pub shelf: Vec<PathBuf>,
    /// Shelf files that leave by themselves (screenshots), and when (seconds since 1970).
    pub shelf_until: Vec<(PathBuf, u64)>,
    pub features: Features,
    /// The Apps page's pinned apps (None: Nova's picks, once the Start menu is read), and the
    /// Start menu's apps as last read.
    pub apps_pinned: Option<Vec<crate::apps::AppEntry>>,
    pub apps_catalog: Vec<crate::apps::AppEntry>,
    /// Quran Radio: its stations as last read, the one chosen (its stream), and the volume.
    pub radio_stations: Vec<crate::radio::Station>,
    pub radio_station: Option<String>,
    #[serde(default = "radio_volume")]
    pub radio_volume: f64,
    /// News already shown, and the day the last one came.
    pub news_seen: Vec<String>,
    pub news_day: u32,
    /// The day (yyyymmdd) the morning card last came.
    pub brief_day: u32,
    /// The last weather, and when it came (seconds since 1970).
    pub weather: Option<(crate::weather::Weather, u64)>,
    /// A smartwatch has been heard from (its Health page shows from then on).
    pub watch_seen: bool,
    pub settings: Settings,
}

impl Store {
    fn path() -> PathBuf {
        let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
        base.join("Hilal").join("state.json")
    }

    /// Reads the saved state. A UTF-8 byte-order mark (what Notepad and PowerShell add) is
    /// skipped. If the file exists but can't be read, it is copied aside as
    /// state.unreadable-<time>.json before starting fresh, so nothing the user made is
    /// overwritten and lost.
    pub fn load() -> Self {
        let path = Self::path();
        let Ok(bytes) = std::fs::read(&path) else { return Self::default() };
        let json = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        match serde_json::from_slice::<Store>(json) {
            Ok(mut store) => {
                store.water.migrate();
                store
            }
            Err(_) => {
                let aside = path.with_file_name(format!("state.unreadable-{}.json", now_secs()));
                let _ = std::fs::copy(&path, aside);
                Self::default()
            }
        }
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            // Write then rename, so a crash mid-save never leaves a half-written file.
            let tmp = path.with_extension("tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_state_with_a_byte_order_mark() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(br#"{"tasks":[{"text":"keep me","done":false}]}"#);
        let json = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
        let store: Store = serde_json::from_slice(json).unwrap();
        assert_eq!(store.tasks[0].text, "keep me");
    }

    #[test]
    fn water_slots_follow_the_window() {
        let w = Water { from_min: 16 * 60 + 30, to_min: 17 * 60 + 30, goal_ml: 3000, bottle_ml: 250, ..Default::default() };
        assert_eq!((w.reminders(), w.per_ml(), w.refills()), (4, 750, 11));
        let at = |h: u32, m: u32, s: u32| h * 3600 + m * 60 + s;
        assert_eq!(w.slot_at(at(16, 37, 29)), None);
        assert_eq!(w.slot_at(at(16, 37, 30)), Some(0));
        assert_eq!(w.slot_at(at(17, 7, 30)), Some(2));
        assert_eq!(w.slot_at(at(17, 31, 0)), None);
        let long = Water { from_min: 16 * 60 + 30, to_min: 19 * 60, goal_ml: 3000, ..Default::default() };
        assert_eq!((long.reminders(), long.per_ml()), (10, 300));
    }

    #[test]
    fn water_window_runs_past_midnight_and_stays_an_hour() {
        let mut w = Water { from_min: 23 * 60, to_min: 60, ..Default::default() };
        assert_eq!(w.window_mins(), 120);
        assert!(w.slot_at(30 * 60).is_some());
        w.shift_end(-90);
        assert_eq!(w.window_mins(), 60);
        w.shift_start(30);
        assert_eq!((w.from_min, w.to_min), (23 * 60 + 30, 30));
    }

    #[test]
    fn empty_bottle_asks_for_a_refill_first() {
        let mut w = Water { bottle_ml: 250, goal_ml: 3000, from_min: 0, to_min: 60, in_bottle_ml: 0, ..Default::default() };
        assert_eq!(w.ask(), Ask::Refill);
        w.refill();
        assert_eq!(w.ask(), Ask::Drink);
        w.drink();
        assert_eq!((w.drunk_ml, w.in_bottle_ml), (750, 0));
    }

    #[test]
    fn task_start_time() {
        let t = Task { time: "09:30-10:00".into(), ..Default::default() };
        assert_eq!(t.start_min(), Some(570));
        assert_eq!(Task::default().start_min(), None);
    }
}
