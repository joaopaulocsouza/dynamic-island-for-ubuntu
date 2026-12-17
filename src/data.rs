//! Background sources: MPRIS media, volume, system stats, battery.
use crate::Ev;
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use tiny_skia::{IntSize, Pixmap};
use zbus::{
    blocking::{fdo::DBusProxy, Connection, Proxy},
    zvariant::{ObjectPath, OwnedValue},
};

#[derive(Clone)]
pub struct Media {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub pos_us: i64,
    pub len_us: i64,
    pub at: Instant,
    pub art: Option<Arc<Pixmap>>,
}

impl Media {
    pub fn position(&self) -> i64 {
        let extra = if self.playing { self.at.elapsed().as_micros() as i64 } else { 0 };
        (self.pos_us + extra).clamp(0, self.len_us.max(0))
    }
}

pub enum Cmd {
    PlayPause,
    Next,
    Previous,
    Seek(f32),
}

struct Player {
    proxy: Proxy<'static>,
    track: Option<String>,
    len_us: i64,
}

pub fn media_thread(tx: Sender<Ev>, cmds: Receiver<Cmd>, want_art: Arc<AtomicBool>) {
    thread::spawn(move || {
        let conn = match Connection::session() {
            Ok(c) => c,
            Err(e) => return eprintln!("media disabled, no session bus: {e}"),
        };
        let mut art: (String, Option<Arc<Pixmap>>) = Default::default();
        let mut had = false;
        loop {
            let found = find_player(&conn);
            match &found {
                Some((_, m, url)) => {
                    let url = if want_art.load(Ordering::Relaxed) { url.as_str() } else { "" };
                    if url != art.0 {
                        art = (url.to_owned(), load_art(url));
                    }
                    let mut m = m.clone();
                    m.art = art.1.clone();
                    if tx.send(Ev::Media(Some(m))).is_err() {
                        return;
                    }
                    had = true;
                }
                None if had => {
                    had = false;
                    let _ = tx.send(Ev::Media(None));
                }
                None => {}
            }
            let wait = Duration::from_millis(if had { 1000 } else { 2500 });
            match cmds.recv_timeout(wait) {
                Ok(cmd) => {
                    if let Some((p, _, _)) = &found {
                        if let Err(e) = run(p, cmd) {
                            eprintln!("media command failed: {e}");
                        }
                        thread::sleep(Duration::from_millis(120));
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    });
}

fn run(p: &Player, cmd: Cmd) -> zbus::Result<()> {
    match cmd {
        Cmd::PlayPause => p.proxy.call("PlayPause", &()),
        Cmd::Next => p.proxy.call("Next", &()),
        Cmd::Previous => p.proxy.call("Previous", &()),
        Cmd::Seek(f) => match &p.track {
            Some(t) => {
                let id = ObjectPath::try_from(t.as_str()).map_err(zbus::zvariant::Error::from)?;
                p.proxy.call("SetPosition", &(id, (p.len_us as f64 * f as f64) as i64))
            }
            None => Ok(()),
        },
    }
}

fn find_player(conn: &Connection) -> Option<(Player, Media, String)> {
    let names = DBusProxy::new(conn).ok()?.list_names().ok()?;
    let mut best = None;
    for name in names {
        if !name.as_str().starts_with("org.mpris.MediaPlayer2.") {
            continue;
        }
        let Ok(proxy) = Proxy::new(
            conn,
            name.to_string(),
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
        ) else {
            continue;
        };
        let Ok(status) = proxy.get_property::<String>("PlaybackStatus") else { continue };
        if status == "Stopped" {
            continue;
        }
        let meta: HashMap<String, OwnedValue> = proxy.get_property("Metadata").unwrap_or_default();
        let get = |k: &str| meta.get(k).and_then(|v| v.try_clone().ok());
        let text = |k: &str| get(k).and_then(|v| String::try_from(v).ok()).unwrap_or_default();
        let len_us = get("mpris:length")
            .and_then(|v| i64::try_from(v.try_clone().ok()?).ok().or(u64::try_from(v).ok().map(|x| x as i64)))
            .unwrap_or(0);
        let track = get("mpris:trackid").and_then(|v| {
            v.try_clone()
                .ok()
                .and_then(|v| zbus::zvariant::OwnedObjectPath::try_from(v).ok())
                .map(|p| p.to_string())
                .or(String::try_from(v).ok())
        });
        let m = Media {
            title: text("xesam:title"),
            artist: get("xesam:artist")
                .and_then(|v| Vec::<String>::try_from(v).ok())
                .map(|a| a.join(", "))
                .unwrap_or_default(),
            playing: status == "Playing",
            // Position is not signalled by MPRIS, so never read it from zbus's property cache
            pos_us: proxy
                .connection()
                .call_method(
                    Some(name.as_str()),
                    "/org/mpris/MediaPlayer2",
                    Some("org.freedesktop.DBus.Properties"),
                    "Get",
                    &("org.mpris.MediaPlayer2.Player", "Position"),
                )
                .ok()
                .and_then(|r| r.body().deserialize::<OwnedValue>().ok())
                .and_then(|v| i64::try_from(v).ok())
                .unwrap_or(0),
            len_us,
            at: Instant::now(),
            art: None,
        };
        let playing = m.playing;
        best = Some((Player { proxy, track, len_us }, m, text("mpris:artUrl")));
        if playing {
            break;
        }
    }
    best
}

fn load_art(url: &str) -> Option<Arc<Pixmap>> {
    let bytes = if let Some(path) = url.strip_prefix("file://") {
        fs::read(percent_decode(path)).ok()?
    } else if url.starts_with("https://") {
        let out = Command::new("curl")
            .args(["-sfL", "--proto", "=https", "--max-time", "5", "--max-filesize", "5000000", "--"])
            .arg(url)
            .output()
            .ok()?;
        out.status.success().then_some(out.stdout)?
    } else {
        return None;
    };
    let img = image::load_from_memory(&bytes).ok()?;
    let rgba = img.resize_to_fill(64, 64, image::imageops::FilterType::Triangle).to_rgba8();
    let mut data = rgba.into_raw();
    for p in data.chunks_exact_mut(4) {
        for i in 0..3 {
            p[i] = (p[i] as u16 * p[3] as u16 / 255) as u8;
        }
    }
    Some(Arc::new(Pixmap::from_vec(data, IntSize::from_wh(64, 64)?)?))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Sleeps on `pactl subscribe`, so it costs nothing until the volume changes.
pub fn volume_thread(tx: Sender<Ev>) {
    thread::spawn(move || {
        let mut cmd = Command::new("pactl");
        cmd.arg("subscribe").env("LC_ALL", "C").stdout(Stdio::piped());
        // die with the island instead of lingering as an orphan
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let Ok(mut child) = cmd.spawn() else { return eprintln!("volume popup disabled: pactl not found") };
        let mut last = read_volume();
        for line in BufReader::new(child.stdout.take().unwrap()).lines() {
            let Ok(line) = line else { break };
            if !line.contains("'change' on sink #") {
                continue;
            }
            let now = read_volume();
            if now != last {
                last = now;
                if let Some((v, muted)) = now {
                    if tx.send(Ev::Volume(v as f32 / 100.0, muted)).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    });
}

fn read_volume() -> Option<(u32, bool)> {
    let out = Command::new("wpctl").args(["get-volume", "@DEFAULT_AUDIO_SINK@"]).env("LC_ALL", "C").output().ok()?;
    parse_volume(&String::from_utf8_lossy(&out.stdout))
}

fn parse_volume(s: &str) -> Option<(u32, bool)> {
    let v: f32 = s.split_whitespace().nth(1)?.parse().ok()?;
    Some(((v * 100.0).round() as u32, s.contains("MUTED")))
}

#[derive(Default, Clone)]
pub struct Stats {
    pub cpu: f32,
    pub ram: f32,
    pub disk: f32,
    pub down_kbs: f32,
    pub up_kbs: f32,
}

/// Samples only while `active` (the System tab is on screen).
pub fn stats_thread(tx: Sender<Ev>, active: Arc<AtomicBool>) {
    thread::spawn(move || {
        let mut prev: Option<((u64, u64), (u64, u64), Instant)> = None;
        loop {
            if !active.load(Ordering::Relaxed) {
                prev = None;
                thread::sleep(Duration::from_millis(400));
                continue;
            }
            let cur = (cpu_times(), net_bytes(), Instant::now());
            if let Some((c0, n0, t0)) = prev {
                let dt = t0.elapsed().as_secs_f32();
                let total = cur.0 .1.saturating_sub(c0.1).max(1);
                let s = Stats {
                    cpu: cur.0 .0.saturating_sub(c0.0) as f32 / total as f32,
                    ram: ram_used(),
                    disk: disk_used(),
                    down_kbs: cur.1 .0.saturating_sub(n0.0) as f32 / 1024.0 / dt,
                    up_kbs: cur.1 .1.saturating_sub(n0.1) as f32 / 1024.0 / dt,
                };
                if tx.send(Ev::Stats(s)).is_err() {
                    return;
                }
            }
            let first = prev.is_none();
            prev = Some(cur);
            thread::sleep(Duration::from_millis(if first { 300 } else { 1500 }));
        }
    });
}

/// (busy, total) jiffies
fn cpu_times() -> (u64, u64) {
    parse_cpu(&fs::read_to_string("/proc/stat").unwrap_or_default())
}

fn parse_cpu(s: &str) -> (u64, u64) {
    let f: Vec<u64> = s.lines().next().unwrap_or("").split_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
    let total: u64 = f.iter().sum();
    let idle = f.get(3).unwrap_or(&0) + f.get(4).unwrap_or(&0);
    (total - idle, total)
}

fn ram_used() -> f32 {
    let s = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| -> f32 {
        s.lines()
            .find_map(|l| l.strip_prefix(k)?.split_whitespace().next()?.parse().ok())
            .unwrap_or(0.0)
    };
    let total = get("MemTotal:");
    if total > 0.0 { 1.0 - get("MemAvailable:") / total } else { 0.0 }
}

fn disk_used() -> f32 {
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c"/".as_ptr(), &mut st) } != 0 || st.f_blocks == 0 {
        return 0.0;
    }
    let used = st.f_blocks - st.f_bfree;
    used as f32 / (used + st.f_bavail).max(1) as f32
}

fn net_bytes() -> (u64, u64) {
    let s = fs::read_to_string("/proc/net/dev").unwrap_or_default();
    s.lines()
        .filter_map(|l| l.split_once(':'))
        // physical interfaces only, otherwise docker/VPN traffic is counted twice
        .filter(|(name, _)| std::path::Path::new(&format!("/sys/class/net/{}/device", name.trim())).exists())
        .fold((0, 0), |acc, (_, rest)| {
            let f: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            (acc.0 + f.first().unwrap_or(&0), acc.1 + f.get(8).unwrap_or(&0))
        })
}

/// (percent, charging)
pub fn battery() -> Option<(u8, bool)> {
    for e in fs::read_dir("/sys/class/power_supply").ok()?.flatten() {
        let p = e.path();
        if !e.file_name().to_string_lossy().starts_with("BAT") {
            continue;
        }
        let Ok(cap) = fs::read_to_string(p.join("capacity")) else { continue };
        let status = fs::read_to_string(p.join("status")).unwrap_or_default();
        return Some((cap.trim().parse().ok()?, status.trim() == "Charging"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsers() {
        assert_eq!(parse_volume("Volume: 0.45\n"), Some((45, false)));
        assert_eq!(parse_volume("Volume: 1.00 [MUTED]\n"), Some((100, true)));
        assert_eq!(parse_volume(""), None);
        assert_eq!(parse_cpu("cpu  10 0 20 60 10 0 0 0 0 0\n"), (30, 100));
        assert_eq!(percent_decode("/a%20b/c%C3%A7.png"), "/a b/cç.png");
    }
}
