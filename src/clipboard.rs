//! Clipboard history. XFixes wakes us when the owner changes; xclip does the transfer.
//! Kept in memory only, never written to disk.
use crate::Ev;
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
        Arc,
    },
    thread,
};
use x11rb::{
    connection::Connection,
    protocol::{
        xfixes::{ConnectionExt as _, SelectionEventMask},
        xproto::ConnectionExt as _,
        Event,
    },
};

fn read(target: &str) -> Option<Vec<u8>> {
    let out = Command::new("timeout").args(["2", "xclip", "-selection", "clipboard", "-o", "-t", target]).output().ok()?;
    out.status.success().then_some(out.stdout)
}

pub fn thread(tx: Sender<Ev>, enabled: Arc<AtomicBool>) {
    thread::spawn(move || {
        let watch = || -> Result<(), Box<dyn std::error::Error>> {
            let (conn, screen) = x11rb::connect(None)?;
            conn.xfixes_query_version(5, 0)?.reply()?;
            let atom = conn.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
            let root = conn.setup().roots[screen].root;
            conn.xfixes_select_selection_input(root, atom, SelectionEventMask::SET_SELECTION_OWNER)?;
            conn.flush()?;
            loop {
                let Event::XfixesSelectionNotify(_) = conn.wait_for_event()? else { continue };
                if !enabled.load(Ordering::Relaxed) {
                    continue;
                }
                let Some(targets) = read("TARGETS") else { continue };
                // password managers flag secrets with this target
                if String::from_utf8_lossy(&targets).contains("x-kde-passwordManagerHint") {
                    continue;
                }
                let Some(bytes) = read("UTF8_STRING").filter(|b| b.len() <= 100_000) else { continue };
                let text = String::from_utf8_lossy(&bytes).into_owned();
                if !text.trim().is_empty() && tx.send(Ev::Clip(text)).is_err() {
                    return Ok(());
                }
            }
        };
        if let Err(e) = watch() {
            eprintln!("clipboard history disabled: {e}");
        }
    });
}

pub fn copy(text: String) {
    thread::spawn(move || {
        let child = Command::new("xclip").args(["-selection", "clipboard", "-i"]).stdin(Stdio::piped()).spawn();
        match child {
            Ok(mut c) => {
                if let Some(mut stdin) = c.stdin.take() {
                    let _ = stdin.write_all(text.as_bytes());
                }
                let _ = c.wait();
            }
            Err(e) => eprintln!("could not copy (is xclip installed?): {e}"),
        }
    });
}

/// Newest first, no duplicates, ten entries.
pub fn remember(history: &mut Vec<String>, text: String) {
    history.retain(|t| *t != text);
    history.insert(0, text);
    history.truncate(10);
}

#[cfg(test)]
mod tests {
    #[test]
    fn newest_first_deduped_capped() {
        let mut h = Vec::new();
        for i in 0..15 {
            super::remember(&mut h, i.to_string());
        }
        super::remember(&mut h, "10".into());
        assert_eq!(h.len(), 10);
        assert_eq!(&h[..3], ["10", "14", "13"]);
    }
}
