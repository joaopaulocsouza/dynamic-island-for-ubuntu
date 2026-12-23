//! Global voice shortcut: GNOME runs `dynamic-island --voice`, which pokes the running
//! island through a socket. The socket also keeps a second island from starting.
use crate::Ev;
use std::{
    error::Error,
    io::{Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    process::Command,
    sync::mpsc::Sender,
    thread,
    time::Duration,
};

fn socket() -> Result<PathBuf, Box<dyn Error>> {
    // XDG_RUNTIME_DIR is private to the user; there is no safe fallback
    let dir = std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is not set")?;
    Ok(PathBuf::from(dir).join("dynamic-island.sock"))
}

pub fn trigger() -> Result<(), Box<dyn Error>> {
    let mut s = UnixStream::connect(socket()?).map_err(|e| format!("the island is not running: {e}"))?;
    s.write_all(b"voice")?;
    Ok(())
}

pub fn listen(tx: Sender<Ev>) -> Result<(), Box<dyn Error>> {
    let path = socket()?;
    if UnixStream::connect(&path).is_ok() {
        return Err("Dynamic Island is already running".into());
    }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
            let mut buf = [0u8; 5];
            if s.read_exact(&mut buf).is_ok() && &buf == b"voice" && tx.send(Ev::VoiceKey).is_err() {
                return;
            }
        }
    });
    Ok(())
}

fn gsettings(args: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = Command::new("gsettings").args(args).output()?;
    if !out.status.success() {
        return Err(format!("gsettings failed: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

const PATH: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/dynamic-island-voice/";

/// The keybinding list with ours added, leaving the user's own entries alone.
fn with_ours(list: &str) -> Option<String> {
    if list.contains(PATH) {
        return None;
    }
    let inner = list.trim().trim_start_matches("@as").trim().trim_start_matches('[').trim_end_matches(']').trim();
    Some(if inner.is_empty() { format!("['{PATH}']") } else { format!("[{inner}, '{PATH}']") })
}

pub fn install() -> Result<(), Box<dyn Error>> {
    const KEYS: &str = "org.gnome.settings-daemon.plugins.media-keys";
    let schema = format!("{KEYS}.custom-keybinding:{PATH}");
    let exe = std::env::current_exe()?;
    let command = format!("'{}' --voice", exe.display());
    // gsettings parses the value as a GVariant, so the string needs its own quotes
    let command = format!("\"{}\"", command.replace('\\', "\\\\").replace('"', "\\\""));
    gsettings(&["set", &schema, "name", "Dynamic Island: voice request"])?;
    gsettings(&["set", &schema, "command", &command])?;
    gsettings(&["set", &schema, "binding", "<Super><Alt>space"])?;
    if let Some(list) = with_ours(&gsettings(&["get", KEYS, "custom-keybindings"])?) {
        gsettings(&["set", KEYS, "custom-keybindings", &list])?;
    }
    println!("Done. Press Super+Alt+Space to talk to your agents.");
    println!("Change or remove it in Settings > Keyboard > Custom Shortcuts.");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_existing_shortcuts() {
        let ours = super::PATH;
        assert_eq!(super::with_ours("@as []").unwrap(), format!("['{ours}']"));
        assert_eq!(super::with_ours("['/a/', '/b/']").unwrap(), format!("['/a/', '/b/', '{ours}']"));
        assert_eq!(super::with_ours(&format!("['{ours}']")), None);
    }
}
