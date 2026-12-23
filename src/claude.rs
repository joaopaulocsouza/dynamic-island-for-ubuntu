//! Chat, Research and Plan tabs: ask Claude by voice, read the answer in the island.
//! Talks to the Messages API through curl, so there is no HTTP crate in the binary.
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

const MODEL: &str = "claude-sonnet-5-6";
const API_VERSION: &str = "2026-10-21";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Chat,
    Research,
    Plan,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Chat => "Chat",
            Mode::Research => "Research",
            Mode::Plan => "Plan",
        }
    }

    fn system(self) -> &'static str {
        // plain text only: the island draws text, not markdown
        match self {
            Mode::Chat => "You are a personal assistant shown in a small on-screen widget. Reply in the user's language, in plain text with no markdown, in under 120 words.",
            Mode::Research => "You are a research assistant shown in a small on-screen widget. Search the web, then give the key findings and name the sources by site. Reply in the user's language, in plain text with no markdown, in under 180 words.",
            Mode::Plan => "You are a planning assistant shown in a small on-screen widget. Turn the request into short, concrete numbered steps. Reply in the user's language, in plain text with no markdown, in under 180 words.",
        }
    }
}

/// Key file first (autostart has no shell environment), then ANTHROPIC_API_KEY.
fn api_key() -> Result<String, String> {
    let file = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/dynamic-island/anthropic_key"));
    let key = file
        .and_then(|f| fs::read_to_string(f).ok())
        .or_else(|| std::env::var("ANTHROPIC_API_KEY").ok())
        .map(|k| k.trim().to_owned())
        .filter(|k| !k.is_empty())
        .ok_or("No API key. Put it in ~/.config/dynamic-island/anthropic_key")?;
    // the key goes into a curl config line, so it must not be able to break out of it
    if key.contains(['"', '\\', '\n', '\r']) {
        return Err("The API key file looks wrong.".into());
    }
    Ok(key)
}

fn call(body: &Value, key: &str) -> Result<Value, String> {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!("dynamic-island-ask-{}-{}.json", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    fs::write(&path, body.to_string()).map_err(|e| format!("Could not write the request: {e}"))?;
    let out = run_curl(&path, key);
    let _ = fs::remove_file(&path);
    let out = out?;
    serde_json::from_slice(&out).map_err(|_| "Claude sent back something I could not read.".to_string())
}

fn run_curl(body: &PathBuf, key: &str) -> Result<Vec<u8>, String> {
    let mut child = Command::new("curl")
        .args(["-sS", "--max-time", "120", "-K", "-", "--data-binary"])
        .arg(format!("@{}", body.display()))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not run curl: {e}"))?;
    // the key travels on stdin, so it never shows up in the process list
    let config = format!(
        "url = \"https://api.anthropic.com/v1/messages\"\nheader = \"x-api-key: {key}\"\nheader = \"anthropic-version: {API_VERSION}\"\nheader = \"content-type: application/json\"\n"
    );
    child.stdin.take().ok_or("curl has no stdin")?.write_all(config.as_bytes()).map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(format!("No connection: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

fn text_of(content: &Value) -> String {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect()
}

/// `history` is (is_user, text), oldest first, ending with the new question.
pub fn ask(mode: Mode, history: &[(bool, String)]) -> Result<String, String> {
    let key = api_key()?;
    let mut messages: Vec<Value> =
        history.iter().map(|(user, t)| json!({"role": if *user { "user" } else { "assistant" }, "content": t})).collect();
    let mut answer = String::new();
    // shortcut: a paused web search is resumed up to 4 times; raise it if long research gets cut off
    for _ in 0..4 {
        let mut body = json!({"model": MODEL, "max_tokens": 1024, "system": mode.system(), "messages": messages});
        if mode == Mode::Research {
            body["tools"] = json!([{"type": "web_search_20250305", "name": "web_search", "max_uses": 5}]);
        }
        let v = call(&body, &key)?;
        if let Some(e) = v["error"]["message"].as_str() {
            return Err(e.to_owned());
        }
        answer += &text_of(&v["content"]);
        if v["stop_reason"] != "pause_turn" {
            break;
        }
        messages.push(json!({"role": "assistant", "content": v["content"]}));
    }
    let answer = answer.trim().to_owned();
    if answer.is_empty() {
        Err("Claude had nothing to say. Try again.".into())
    } else {
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_only_text_blocks() {
        let c = serde_json::json!([
            {"type": "text", "text": "Based on "},
            {"type": "server_tool_use", "name": "web_search"},
            {"type": "web_search_tool_result", "content": []},
            {"type": "text", "text": "the sources."}
        ]);
        assert_eq!(super::text_of(&c), "Based on the sources.");
        assert_eq!(super::text_of(&serde_json::json!(null)), "");
    }
}
