//! Quran Radio's feed: Hilal reads a station's MP3 stream itself, cuts it into its frames,
//! and hands Windows' player those, one at a time, with their times (a MediaStreamSource).
//! Left to read the stream itself, the player stalls now and then for many seconds though
//! the station sends steadily (its MP3 changes bitrate frame to frame, which the player
//! misjudges, it seems); and it keeps the stream in the browser cache, so with that drive
//! full it can't play at all. Fed here, it has a cushion of a few seconds always, and needs
//! no disk. Should the station stop sending, it's asked again behind the player's back.

use std::collections::VecDeque;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::Core::{AudioStreamDescriptor, MediaStreamSample, MediaStreamSource, MediaStreamSourceSampleRequestedEventArgs, MediaStreamSourceStartingEventArgs};
use windows::Media::MediaProperties::AudioEncodingProperties;
use windows::Storage::Streams::DataWriter;

/// Sound in hand before playing starts (and again after running dry).
const CUSHION: f64 = 3.0;
/// Most sound kept ahead (more is dropped from the front, so it stays live).
const MOST: f64 = 20.0;
/// No sound from the station for this long: it's asked again.
const SILENT: Duration = Duration::from_secs(5);

/// The stream's kind, from its first frames.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Format {
    pub sample_rate: u32,
    pub channels: u32,
    pub kbps: u32,
}

/// An MPEG audio frame header at `d[0..4]`: its length in bytes, seconds of sound, kind.
fn frame(d: &[u8]) -> Option<(usize, f64, Format)> {
    if d.len() < 4 || d[0] != 0xFF || d[1] & 0xE0 != 0xE0 {
        return None;
    }
    let (ver, layer, bi, si, pad) = ((d[1] >> 3) & 3, (d[1] >> 1) & 3, (d[2] >> 4) as usize, ((d[2] >> 2) & 3) as usize, ((d[2] >> 1) & 1) as usize);
    // Layer III only; no "reserved" version, bitrate or rate.
    if layer != 1 || ver == 1 || bi == 0 || bi == 15 || si == 3 {
        return None;
    }
    const V1: [u32; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
    const V2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let kbps = if ver == 3 { V1[bi] } else { V2[bi] };
    let rate = match ver {
        3 => [44100, 48000, 32000][si],
        2 => [22050, 24000, 16000][si],
        _ => [11025, 12000, 8000][si],
    };
    let samples = if ver == 3 { 1152 } else { 576 };
    let len = samples / 8 * kbps as usize * 1000 / rate as usize + pad;
    let channels = if d[3] >> 6 == 3 { 1 } else { 2 };
    Some((len, samples as f64 / rate as f64, Format { sample_rate: rate, channels, kbps }))
}

#[derive(Default)]
struct Frames {
    /// Frames in hand: their bytes and seconds.
    queue: VecDeque<(Vec<u8>, f64)>,
    seconds: f64,
    format: Option<Format>,
    /// The station isn't MP3 (or never answered): can't be fed.
    unfit: bool,
    /// Playing (else waiting for a cushion).
    flowing: bool,
    /// The next frame's time, in 100 ns ticks.
    next: i64,
}

type Shared = Arc<(Mutex<Frames>, Condvar)>;

/// A station being read. Dropped, it stops.
pub struct Feed {
    shared: Shared,
    stop: Arc<AtomicBool>,
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.shared.1.notify_all();
    }
}

/// Starts reading `station`.
pub fn start(station: &str) -> Feed {
    let stop = Arc::new(AtomicBool::new(false));
    let shared: Shared = Arc::new((Mutex::new(Frames::default()), Condvar::new()));
    let (st, sh, station) = (stop.clone(), shared.clone(), station.to_owned());
    std::thread::spawn(move || read(&station, &st, &sh));
    Feed { shared, stop }
}

/// The station, read and cut into frames as it comes (asked again when it stops sending).
fn read(station: &str, stop: &AtomicBool, shared: &Shared) {
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(SILENT).redirects(0).user_agent("Hilal").build();
    let mut buf = vec![0u8; 16 << 10];
    let mut tries = 0;
    while !stop.load(Ordering::Relaxed) {
        let Some(resp) = open(&agent, station) else {
            tries += 1;
            if tries >= 3 && shared.0.lock().unwrap().format.is_none() {
                shared.0.lock().unwrap().unfit = true;
                shared.1.notify_all();
            }
            std::thread::sleep(Duration::from_secs(1));
            continue;
        };
        let kind = resp.content_type().to_ascii_lowercase();
        if !(kind.contains("mpeg") || kind.contains("mp3")) {
            crate::ui::trace(&format!("[radio] the station sends {kind}: not fed"));
            shared.0.lock().unwrap().unfit = true;
            shared.1.notify_all();
            return;
        }
        let mut from = resp.into_reader();
        let mut pending: Vec<u8> = Vec::new();
        while !stop.load(Ordering::Relaxed) {
            let n = match from.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            pending.extend_from_slice(&buf[..n]);
            // Whole frames out: each where a header is followed by another where its
            // length says (anything else is skipped a byte at a time).
            let mut at = 0;
            let mut out = Vec::new();
            while at + 4 <= pending.len() {
                match frame(&pending[at..]) {
                    Some((len, secs, f)) if len >= 4 => {
                        if at + len + 4 > pending.len() {
                            break;
                        }
                        if frame(&pending[at + len..]).is_some() {
                            out.push((pending[at..at + len].to_vec(), secs, f));
                            at += len;
                        } else {
                            at += 1;
                        }
                    }
                    _ => at += 1,
                }
            }
            pending.drain(..at);
            if out.is_empty() {
                continue;
            }
            let mut s = shared.0.lock().unwrap();
            for (bytes, secs, f) in out {
                s.format.get_or_insert(f);
                s.queue.push_back((bytes, secs));
                s.seconds += secs;
            }
            // Too far ahead: drop from the front, back to the cushion's double.
            if s.seconds > MOST {
                while s.seconds > CUSHION * 2.0 {
                    let Some((_, secs)) = s.queue.pop_front() else { break };
                    s.seconds -= secs;
                }
            }
            drop(s);
            shared.1.notify_all();
        }
        crate::ui::trace("[radio] the station stopped sending: asking again");
    }
}

/// The station's stream, its redirects followed by hand: some (radiojar's) go from https
/// to plain http with a short-lived token, which the agent won't do by itself.
fn open(agent: &ureq::Agent, station: &str) -> Option<ureq::Response> {
    let mut at = station.to_owned();
    for _ in 0..5 {
        let resp = agent.get(&at).call().ok()?;
        if !(300..400).contains(&resp.status()) {
            return Some(resp);
        }
        match resp.header("location") {
            Some(next) if next.starts_with("http://") || next.starts_with("https://") => at = next.to_owned(),
            _ => return None,
        }
    }
    None
}

impl Feed {
    /// The stream's kind once its first frames are in; Err if it can't be fed.
    pub fn format(&self) -> Result<Option<Format>, ()> {
        let s = self.shared.0.lock().unwrap();
        if s.unfit {
            Err(())
        } else {
            Ok(s.format)
        }
    }

    /// The player's source: the frames, as the player asks for them (waiting for a cushion
    /// to start with, and again if it runs dry).
    pub fn source(&self) -> windows::core::Result<MediaStreamSource> {
        let f = self.format().ok().flatten().ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        let props = AudioEncodingProperties::CreateMp3(f.sample_rate, f.channels, f.kbps * 1000)?;
        let mss = MediaStreamSource::CreateFromDescriptor(&AudioStreamDescriptor::Create(&props)?)?;
        mss.SetCanSeek(false)?;
        mss.SetBufferTime(TimeSpan { Duration: 5_000_000 })?;
        mss.Starting(&TypedEventHandler::new(|_, a: &Option<MediaStreamSourceStartingEventArgs>| {
            if let Some(a) = a {
                a.Request()?.SetActualStartPosition(TimeSpan { Duration: 0 })?;
            }
            Ok(())
        }))?;
        let (shared, stop) = (self.shared.clone(), self.stop.clone());
        mss.SampleRequested(&TypedEventHandler::new(move |_, a: &Option<MediaStreamSourceSampleRequestedEventArgs>| {
            let Some(a) = a else { return Ok(()) };
            let (lock, more) = &*shared;
            let mut s = lock.lock().unwrap();
            loop {
                if stop.load(Ordering::Relaxed) {
                    // (No sample: the end.)
                    return Ok(());
                }
                if !s.queue.is_empty() && (s.flowing || s.seconds >= CUSHION) {
                    s.flowing = true;
                    break;
                }
                if s.queue.is_empty() && s.flowing {
                    s.flowing = false;
                    crate::ui::trace("[radio] ran dry: waiting for a cushion again");
                }
                s = more.wait_timeout(s, Duration::from_millis(200)).unwrap().0;
            }
            let (bytes, secs) = s.queue.pop_front().unwrap();
            s.seconds -= secs;
            let at = s.next;
            let ticks = (secs * 10_000_000.0).round() as i64;
            s.next += ticks;
            drop(s);
            let w = DataWriter::new()?;
            w.WriteBytes(&bytes)?;
            let sample = MediaStreamSample::CreateFromBuffer(&w.DetachBuffer()?, TimeSpan { Duration: at })?;
            sample.SetDuration(TimeSpan { Duration: ticks })?;
            a.Request()?.SetSample(&sample)?;
            Ok(())
        }))?;
        Ok(mss)
    }
}

#[cfg(test)]
mod tests {
    use super::frame;

    #[test]
    fn reads_frame_headers() {
        // MPEG-1 Layer III, 128 kbps, 44.1 kHz, no padding, stereo: 417 bytes, 1152 samples.
        let (len, secs, f) = frame(&[0xFF, 0xFB, 0x90, 0x00]).unwrap();
        assert_eq!(len, 417);
        assert!((secs - 1152.0 / 44100.0).abs() < 1e-9);
        assert_eq!((f.sample_rate, f.channels, f.kbps), (44100, 2, 128));
        // Mono, padded, 64 kbps.
        let (len, _, f) = frame(&[0xFF, 0xFB, 0x52, 0xC0]).unwrap();
        assert_eq!((len, f.channels, f.kbps), (209, 1, 64));
        assert!(frame(&[0xFF, 0xFB, 0xF0, 0x00]).is_none()); // bitrate "bad"
        assert!(frame(&[0x00, 0xFB, 0x90, 0x00]).is_none());
    }
}
