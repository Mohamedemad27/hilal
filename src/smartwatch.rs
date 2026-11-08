//! The smartwatch (Nova mode): an oraimo watch near the PC (the Nova AM's kind) tells Hilal
//! what it measures, over Bluetooth, as it does its own app: the heart rate, which it takes
//! on its own every minute or so, and the blood oxygen, when measured on it. Hilal only
//! listens: it asks the watch's results channel (0x33F2, in its service 0x55FF) to send, and
//! sends the watch nothing else. No pairing; the phone stays connected as it was.
//!
//! What the watch says there, as worked out by listening: a measurement starting
//! "<kind> 11", its result "<kind> 00 00 <value>"; the kinds E5 (heart rate, per minute)
//! and 34 (blood oxygen, %); 44 is another (likely the stress level), kept aside till known.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::GUID;
use windows::Devices::Bluetooth::Advertisement::{BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher, BluetoothLEScanningMode};
use windows::Devices::Bluetooth::GenericAttributeProfile::{GattClientCharacteristicConfigurationDescriptorValue, GattCommunicationStatus, GattValueChangedEventArgs};
use windows::Devices::Bluetooth::{BluetoothCacheMode, BluetoothConnectionStatus, BluetoothLEDevice};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::DataReader;

/// The watches it knows (by the start of their name).
const NAMES: [&str; 1] = ["oraimo watch"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    HeartRate,
    Oxygen,
    /// One not yet known (its code).
    Other(u8),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Connected to the watch (its name).
    Connected(String),
    /// The watch is gone (out of reach, or off).
    Lost,
    /// It started measuring.
    Measuring(Kind),
    /// A result.
    Reading(Kind, u8),
}

/// What a message from the watch's results channel says (None: not one of those).
pub fn parse(bytes: &[u8]) -> Option<Event> {
    let kind = |op: u8| match op {
        0xE5 => Kind::HeartRate,
        0x34 => Kind::Oxygen,
        o => Kind::Other(o),
    };
    match *bytes {
        [op @ (0xE5 | 0x34 | 0x44), 0x11] => Some(Event::Measuring(kind(op))),
        [op @ (0xE5 | 0x34 | 0x44), 0x00, 0x00, v] => {
            let k = kind(op);
            let sane = match k {
                Kind::HeartRate => (25..=230).contains(&v),
                Kind::Oxygen => (70..=100).contains(&v),
                Kind::Other(_) => true,
            };
            sane.then_some(Event::Reading(k, v))
        }
        _ => None,
    }
}

/// The listening, in the background. Dropped, it stops (and lets the watch go).
pub struct Watch {
    pub events: Receiver<Event>,
    stop: Arc<AtomicBool>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub fn start() -> Watch {
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    std::thread::spawn(move || run(&tx, &s));
    Watch { events: rx, stop }
}

/// A standard 16-bit Bluetooth id as a full one.
fn uuid16(id: u16) -> GUID {
    GUID::from_values(id as u32, 0x0000, 0x1000, [0x80, 0x00, 0x00, 0x80, 0x5F, 0x9B, 0x34, 0xFB])
}

/// Looks for the watch; once found, listens till it's gone; then, after a while, again.
fn run(tx: &Sender<Event>, stop: &AtomicBool) {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    while !stop.load(Ordering::Relaxed) {
        if let Some((addr, name)) = find(stop) {
            match listen(addr, &name, tx, stop) {
                Ok(()) => {}
                Err(e) => crate::ui::trace(&format!("[watch] {name}: {}", e.message())),
            }
        }
        // (Not found, or gone: looked for again in half a minute.)
        for _ in 0..30 {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

/// A known watch announcing itself nearby (8 s of listening at most): its address and name.
fn find(stop: &AtomicBool) -> Option<(u64, String)> {
    let found: Arc<std::sync::Mutex<Option<(u64, String)>>> = Arc::default();
    let w = BluetoothLEAdvertisementWatcher::new().ok()?;
    w.SetScanningMode(BluetoothLEScanningMode::Active).ok()?;
    let f = found.clone();
    w.Received(&TypedEventHandler::new(move |_, a: &Option<BluetoothLEAdvertisementReceivedEventArgs>| {
        let Some(a) = a else { return Ok(()) };
        let name = a.Advertisement()?.LocalName()?.to_string();
        if NAMES.iter().any(|n| name.to_lowercase().starts_with(n)) {
            *f.lock().unwrap() = Some((a.BluetoothAddress()?, name));
        }
        Ok(())
    }))
    .ok()?;
    w.Start().ok()?;
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until && found.lock().unwrap().is_none() && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(250));
    }
    let _ = w.Stop();
    let out = found.lock().unwrap().take();
    out
}

/// Connects and listens to the watch's results till it's gone (20 s out of reach).
fn listen(addr: u64, name: &str, tx: &Sender<Event>, stop: &AtomicBool) -> windows::core::Result<()> {
    let dev = BluetoothLEDevice::FromBluetoothAddressAsync(addr)?.get()?;
    let svcs = dev.GetGattServicesForUuidWithCacheModeAsync(uuid16(0x55FF), BluetoothCacheMode::Uncached)?.get()?;
    if svcs.Status()? != GattCommunicationStatus::Success || svcs.Services()?.Size()? == 0 {
        dev.Close()?;
        return Ok(());
    }
    let svc = svcs.Services()?.GetAt(0)?;
    let chars = svc.GetCharacteristicsForUuidWithCacheModeAsync(uuid16(0x33F2), BluetoothCacheMode::Uncached)?.get()?;
    if chars.Status()? != GattCommunicationStatus::Success || chars.Characteristics()?.Size()? == 0 {
        svc.Close()?;
        dev.Close()?;
        return Ok(());
    }
    let results = chars.Characteristics()?.GetAt(0)?;
    let t = tx.clone();
    let token = results.ValueChanged(&TypedEventHandler::new(move |_, a: &Option<GattValueChangedEventArgs>| {
        let Some(a) = a else { return Ok(()) };
        let buf = a.CharacteristicValue()?;
        let reader = DataReader::FromBuffer(&buf)?;
        let mut bytes = vec![0u8; buf.Length()? as usize];
        reader.ReadBytes(&mut bytes)?;
        crate::ui::trace(&format!("[watch] heard {}", bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")));
        if let Some(e) = parse(&bytes) {
            let _ = t.send(e);
        }
        Ok(())
    }))?;
    let status = results.WriteClientCharacteristicConfigurationDescriptorAsync(GattClientCharacteristicConfigurationDescriptorValue::Notify)?.get()?;
    if status != GattCommunicationStatus::Success {
        crate::ui::trace(&format!("[watch] {name}: it wouldn't send ({status:?})"));
        svc.Close()?;
        dev.Close()?;
        return Ok(());
    }
    crate::ui::trace(&format!("[watch] listening to {name}"));
    let _ = tx.send(Event::Connected(name.to_owned()));
    let mut away = 0;
    while !stop.load(Ordering::Relaxed) && away < 10 {
        std::thread::sleep(Duration::from_secs(2));
        away = if dev.ConnectionStatus()? == BluetoothConnectionStatus::Connected { 0 } else { away + 1 };
    }
    // (Told to stop sending, then let go.)
    let _ = results.WriteClientCharacteristicConfigurationDescriptorAsync(GattClientCharacteristicConfigurationDescriptorValue::None).and_then(|op| op.get());
    let _ = results.RemoveValueChanged(token);
    svc.Close()?;
    dev.Close()?;
    crate::ui::trace(&format!("[watch] {name}: gone"));
    let _ = tx.send(Event::Lost);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_watch_said() {
        // As heard from an oraimo Watch Nova AM.
        assert_eq!(parse(&[0xE5, 0x11]), Some(Event::Measuring(Kind::HeartRate)));
        assert_eq!(parse(&[0xE5, 0x00, 0x00, 0x58]), Some(Event::Reading(Kind::HeartRate, 88)));
        assert_eq!(parse(&[0x34, 0x00, 0x00, 0x63]), Some(Event::Reading(Kind::Oxygen, 99)));
        assert_eq!(parse(&[0x44, 0x00, 0x00, 0x35]), Some(Event::Reading(Kind::Other(0x44), 53)));
        // The 5-minute record, and nonsense: not results.
        assert_eq!(parse(&[0xF7, 0x03, 0x07, 0xEA, 0x0B, 0x08, 0x02, 0x08, 0x5D]), None);
        assert_eq!(parse(&[0xE5, 0x00, 0x00, 0x00]), None);
        assert_eq!(parse(&[0x34, 0x00, 0x00, 0x20]), None);
    }
}
