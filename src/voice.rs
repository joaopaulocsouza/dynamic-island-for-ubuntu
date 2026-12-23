//! Voice prompts: record with pw-record, transcribe locally with whisper.cpp,
//! let the user review the text, then send it to an agent through Orca.
use crate::{agents, claude::Mode, Ev};
use std::{
    fs,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::Sender,
    thread,
    time::{Duration, Instant},
};

const MAX_RECORDING: Duration = Duration::from_secs(60);

pub enum Stage {
    Recording { child: Child, since: Instant },
    Transcribing,
    /// transcribed, but no agent chosen yet (global shortcut)
    Pick(String),
    Review(String),
    Sending,
    Note(String),
}

pub enum Target {
    Unset,
    Agent { pane: String, title: String },
    New { repo: String, name: String },
    /// a question for Claude (Chat, Research or Plan tab)
    Ask(Mode),
}

pub struct Session {
    target: Target,
    pub stage: Stage,
    /// results from a cancelled or older attempt carry an older id and are dropped
    id: u64,
}

pub enum Outcome {
    Heard(Result<String, String>),
    Sent(Result<(), String>),
}

pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share"))
        .join("dynamic-island")
}

fn wav_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(data_dir);
    dir.join(format!("dynamic-island-voice-{}.wav", std::process::id()))
}

fn record() -> Stage {
    let dir = data_dir();
    if !dir.join("whisper-cli").exists() || !dir.join("model.bin").exists() {
        return Stage::Note("Voice is not set up yet. Run ./voice-setup.sh in the project folder.".into());
    }
    let mut cmd = Command::new("pw-record");
    cmd.args(["--rate", "16000", "--channels", "1", "--format", "s16"]).arg(wav_path());
    // never leave the microphone open if the island dies
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGINT);
            // background launches inherit SIGINT ignored, and SIGINT is how we stop it
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(child) => Stage::Recording { child, since: Instant::now() },
        Err(e) => Stage::Note(format!("Could not use the microphone: {e}")),
    }
}

fn stop(mut child: Child) {
    // SIGINT lets pw-record finish the WAV header
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    let _ = child.wait();
}

fn transcribe() -> Result<String, String> {
    let (dir, wav) = (data_dir(), wav_path());
    let out = Command::new(dir.join("whisper-cli"))
        .arg("-m").arg(dir.join("model.bin"))
        .arg("-f").arg(&wav)
        .args(["-l", "auto", "-nt", "-np"])
        .stderr(Stdio::null())
        .output();
    let _ = fs::remove_file(&wav);
    let out = out.map_err(|e| format!("Could not run whisper: {e}"))?;
    if !out.status.success() {
        return Err("Speech recognition failed. Try again.".into());
    }
    clean(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| "I didn't hear anything. Try again.".into())
}

fn clean(raw: &str) -> Option<String> {
    let text: String = raw
        .lines()
        .map(str::trim)
        // whisper marks silence and noise as [BLANK_AUDIO], (music), ...
        .filter(|l| !(l.starts_with('[') && l.ends_with(']')) && !(l.starts_with('(') && l.ends_with(')')))
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ");
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    // a leading dash could be read as a flag by the Orca CLI
    let text = text.trim_start_matches(['-', ' ']);
    (!text.is_empty()).then(|| text.to_owned())
}

impl Session {
    #[cfg(test)]
    pub fn demo(stage: Stage) -> Self {
        Session { target: Target::Agent { pane: String::new(), title: "Remove the RAG feature".into() }, stage, id: 0 }
    }

    pub fn start(target: Target, id: u64) -> Self {
        Session { target, stage: record(), id }
    }

    pub fn title(&self) -> String {
        match &self.target {
            Target::Unset => "Speak, then choose the agent".into(),
            Target::Agent { title, .. } => format!("To: {title}"),
            Target::New { name, .. } => format!("New agent in {name}"),
            Target::Ask(m) => format!("{}  ·  ask Claude", m.name()),
        }
    }

    pub fn choose(&mut self, pane: String, title: String) {
        if let Stage::Pick(text) = &self.stage {
            self.stage = Stage::Review(text.clone());
            self.target = Target::Agent { pane, title };
        }
    }

    /// The reviewed text of a question for Claude, ready to send.
    pub fn ask_text(&self) -> Option<(Mode, String)> {
        match (&self.target, &self.stage) {
            (Target::Ask(m), Stage::Review(t)) => Some((*m, t.clone())),
            _ => None,
        }
    }

    /// The main (right-hand) button. Returns false when the session is over.
    pub fn confirm(&mut self, tx: &Sender<Ev>) -> bool {
        let (tx, id) = (tx.clone(), self.id);
        match std::mem::replace(&mut self.stage, Stage::Transcribing) {
            Stage::Recording { child, .. } => {
                thread::spawn(move || {
                    stop(child);
                    let _ = tx.send(Ev::Voice(id, Outcome::Heard(transcribe())));
                });
            }
            Stage::Review(text) => {
                let send: Box<dyn FnOnce() -> Result<(), String> + Send> = match &self.target {
                    Target::Unset => {
                        self.stage = Stage::Pick(text);
                        return true;
                    }
                    // main.rs sends these itself (see ask_text)
                    Target::Ask(_) => {
                        self.stage = Stage::Review(text);
                        return true;
                    }
                    Target::Agent { pane, .. } => {
                        let pane = pane.clone();
                        Box::new(move || agents::send(&pane, &text))
                    }
                    Target::New { repo, .. } => {
                        let repo = repo.clone();
                        Box::new(move || agents::create(&repo, &text))
                    }
                };
                self.stage = Stage::Sending;
                thread::spawn(move || {
                    let _ = tx.send(Ev::Voice(id, Outcome::Sent(send())));
                });
            }
            Stage::Note(_) => return false,
            other => self.stage = other,
        }
        true
    }

    pub fn cancel(self) {
        if let Stage::Recording { child, .. } = self.stage {
            stop(child);
            let _ = fs::remove_file(wav_path());
        }
    }

    pub fn retry(&mut self) {
        self.stage = record();
    }

    pub fn finish(&mut self, id: u64, outcome: Outcome) {
        if id != self.id {
            return;
        }
        self.stage = match outcome {
            Outcome::Heard(Ok(text)) if matches!(self.target, Target::Unset) => Stage::Pick(text),
            Outcome::Heard(Ok(text)) => Stage::Review(text),
            Outcome::Sent(Ok(())) => Stage::Note("Sent!".into()),
            Outcome::Heard(Err(e)) | Outcome::Sent(Err(e)) => Stage::Note(e),
        };
    }

    pub fn timed_out(&self) -> bool {
        matches!(&self.stage, Stage::Recording { since, .. } if since.elapsed() >= MAX_RECORDING)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cleans_whisper_output() {
        assert_eq!(super::clean("  Fix the\n login bug. \n"), Some("Fix the login bug.".into()));
        assert_eq!(super::clean("[BLANK_AUDIO]\n"), None);
        assert_eq!(super::clean("- --help me"), Some("help me".into()));
        assert_eq!(super::clean("a\u{1b}b"), Some("ab".into()));
    }
}
