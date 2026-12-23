//! Optional wake phrase ("hey island"): listens to the microphone and opens the voice panel
//! when it hears the phrase. Off by default (`wake_word = true` in the config). A loudness gate
//! keeps whisper idle until someone speaks, so it costs almost nothing in a quiet room.
use crate::{voice, Ev};
use std::{
    collections::VecDeque,
    fs,
    io::Read,
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::Sender,
        Arc,
    },
    thread,
    time::Duration,
};

const RATE: usize = 16_000;
const CHUNK: usize = RATE / 10; // 100 ms
const PREROLL: usize = 3; // keep the 0.3 s before the voice starts, so the first word isn't cut
const QUIET_CHUNKS: usize = 6; // 0.6 s of quiet ends an utterance
const MAX_CHUNKS: usize = 40; // a wake phrase is short: never transcribe more than 4 s

/// True when `text` contains `phrase`, ignoring case and punctuation.
pub fn matches(text: &str, phrase: &str) -> bool {
    let norm = |s: &str| {
        let kept: String = s.to_lowercase().chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect();
        kept.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let p = norm(phrase);
    !p.is_empty() && norm(text).contains(&p)
}

fn rms(s: &[i16]) -> f32 {
    (s.iter().map(|&x| (x as f32).powi(2)).sum::<f32>() / s.len().max(1) as f32).sqrt()
}

fn wav(samples: &[i16]) -> Vec<u8> {
    let data = samples.len() as u32 * 2;
    let mut w = Vec::with_capacity(44 + data as usize);
    w.extend(b"RIFF");
    w.extend((36 + data).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes()); // PCM
    w.extend(1u16.to_le_bytes()); // mono
    w.extend((RATE as u32).to_le_bytes());
    w.extend((RATE as u32 * 2).to_le_bytes());
    w.extend(2u16.to_le_bytes());
    w.extend(16u16.to_le_bytes());
    w.extend(b"data");
    w.extend(data.to_le_bytes());
    w.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    w
}

fn heard(samples: &[i16], phrase: &str) -> bool {
    let dir = voice::data_dir();
    let tmp = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| dir.clone());
    let path = tmp.join(format!("dynamic-island-wake-{}.wav", std::process::id()));
    if fs::write(&path, wav(samples)).is_err() {
        return false;
    }
    let out = Command::new(dir.join("whisper-cli"))
        .arg("-m").arg(dir.join("model.bin"))
        .arg("-f").arg(&path)
        .args(["-l", "auto", "-nt", "-np"])
        .stderr(Stdio::null())
        .output();
    let _ = fs::remove_file(&path);
    out.ok().filter(|o| o.status.success()).is_some_and(|o| matches(&String::from_utf8_lossy(&o.stdout), phrase))
}

/// Runs for the life of the app; listens only while `on` is true (voice off, or a session open, means false).
pub fn thread(tx: Sender<Ev>, on: Arc<AtomicBool>, phrase: String) {
    thread::spawn(move || loop {
        let ready = voice::data_dir().join("whisper-cli").exists() && voice::data_dir().join("model.bin").exists();
        if !ready {
            thread::sleep(Duration::from_secs(30));
        } else if on.load(Relaxed) {
            listen(&tx, &on, &phrase);
            thread::sleep(Duration::from_secs(1));
        } else {
            thread::sleep(Duration::from_millis(500));
        }
    });
}

fn listen(tx: &Sender<Ev>, on: &AtomicBool, phrase: &str) {
    let mut cmd = Command::new("pw-record");
    cmd.args(["--rate", "16000", "--channels", "1", "--format", "s16", "-"]).stdout(Stdio::piped()).stderr(Stdio::null());
    // never leave the microphone open if the island dies
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    let Ok(mut child) = cmd.spawn() else { return };
    let mut out = child.stdout.take().expect("piped stdout");
    // pw-record writes an AU header (".snd", little endian) whose second field is its own length
    let mut head = [0u8; 8];
    let ok = out.read_exact(&mut head).is_ok() && &head[..4] == b"dns." && {
        let skip = u32::from_le_bytes([head[4], head[5], head[6], head[7]]).saturating_sub(8).min(4096) as usize;
        out.read_exact(&mut vec![0u8; skip]).is_ok()
    };
    if ok {
        let (mut floor, mut quiet, mut speaking) = (300.0f32, 0usize, false);
        let (mut pre, mut utter): (VecDeque<Vec<i16>>, Vec<i16>) = (VecDeque::new(), vec![]);
        let mut raw = vec![0u8; CHUNK * 2];
        while on.load(Relaxed) && out.read_exact(&mut raw).is_ok() {
            let s: Vec<i16> = raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            let level = rms(&s);
            let loud = level > (floor * 3.0).max(500.0);
            if !speaking {
                if loud {
                    (speaking, quiet) = (true, 0);
                    utter = pre.drain(..).flatten().collect();
                    utter.extend(&s);
                } else {
                    floor = floor * 0.95 + level * 0.05;
                    pre.push_back(s);
                    if pre.len() > PREROLL {
                        pre.pop_front();
                    }
                }
                continue;
            }
            utter.extend(&s);
            quiet = if loud { 0 } else { quiet + 1 };
            if quiet >= QUIET_CHUNKS || utter.len() >= MAX_CHUNKS * CHUNK {
                speaking = false;
                // under 0.3 s is a click, not a phrase
                if utter.len() >= 3 * CHUNK && heard(&utter, phrase) {
                    let _ = tx.send(Ev::VoiceKey);
                    break;
                }
                utter.clear();
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    #[test]
    fn matches_phrase_loosely() {
        assert!(super::matches("  Hey, Island!  open up", "hey island"));
        assert!(super::matches("EI ILHA.", "ei ilha"));
        assert!(!super::matches("hey there", "hey island"));
        assert!(!super::matches("anything", ""));
    }

    #[test]
    fn wav_header_matches_data() {
        let w = super::wav(&[1, 2, 3]);
        assert_eq!(w.len(), 44 + 6);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 6);
    }

    #[test]
    fn loudness() {
        assert_eq!(super::rms(&[]), 0.0);
        assert!((super::rms(&[3, -3, 3, -3]) - 3.0).abs() < 1e-4);
    }
}
