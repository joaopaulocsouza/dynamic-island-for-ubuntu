//! Running AI agents: Orca's own list, plus agent CLIs started in other terminals.
use crate::Ev;
use serde_json::Value;
use std::{
    fs,
    path::Path,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
        Arc,
    },
    thread,
    time::Duration,
};

#[derive(Clone, PartialEq, Debug)]
pub struct Agent {
    pub kind: String,
    pub title: String,
    pub project: String,
    pub activity: String,
    pub state: String,
    /// when it entered `state`, unix ms
    pub since_ms: Option<i64>,
    pub path: Option<String>,
    /// Orca "tabId:leafId"; None for agents outside Orca, which cannot be focused
    pub pane: Option<String>,
}

/// Never plain `orca`: outside Orca's terminals that is the GNOME screen reader.
fn orca(args: &[&str]) -> Option<Value> {
    run(args).filter(|v| v["ok"] == true)
}

fn run(args: &[&str]) -> Option<Value> {
    let home = std::env::var("HOME").unwrap_or_default();
    let bin = [format!("{home}/.local/bin/orca-ide"), "/opt/Orca/resources/bin/orca-ide".into()]
        .into_iter()
        .find(|p| Path::new(p).exists())?;
    // shortcut: no timeout, a hung CLI freezes this list; add one if that happens
    let out = Command::new(bin).args(args).arg("--json").output().ok()?;
    serde_json::from_slice(&out.stdout).ok()
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse(v: &Value) -> Vec<Agent> {
    let mut out = Vec::new();
    for w in v["result"]["worktrees"].as_array().into_iter().flatten() {
        for a in w["agents"].as_array().into_iter().flatten() {
            let s = |k: &str| a[k].as_str().filter(|s| !s.trim().is_empty());
            let kind = s("agentType").unwrap_or("agent");
            let title = s("conversationName").or(s("taskTitle")).or(s("displayName")).or(s("prompt")).unwrap_or(kind);
            let state = s("state").unwrap_or("unknown");
            let text = |v: &Value| v.as_str().map(one_line).filter(|s| !s.is_empty());
            let activity = text(&a["programStatus"]["message"])
                .or(text(&a["toolName"]))
                .or(text(&a["lastAssistantMessage"]))
                .or(text(&a["prompt"]))
                .unwrap_or_default();
            out.push(Agent {
                kind: kind.to_owned(),
                title: one_line(title),
                project: w["repo"].as_str().unwrap_or("orca").to_owned(),
                activity,
                since_ms: a["stateStartedAt"].as_i64(),
                path: w["path"].as_str().map(str::to_owned),
                state: state.to_owned(),
                pane: s("paneKey").map(str::to_owned),
            });
        }
    }
    out
}

fn outside_orca() -> Vec<Agent> {
    const NAMES: [&str; 7] = ["claude", "codex", "gemini", "opencode", "aider", "cursor-agent", "copilot"];
    let mut out = Vec::new();
    for e in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let p = e.path();
        let Ok(comm) = fs::read_to_string(p.join("comm")) else { continue };
        let comm = comm.trim();
        if !NAMES.contains(&comm) {
            continue;
        }
        // no controlling terminal: a daemon or helper, not a session
        let stat = fs::read_to_string(p.join("stat")).unwrap_or_default();
        let tty = stat.rsplit_once(") ").and_then(|(_, r)| r.split(' ').nth(4));
        if tty.is_none_or(|t| t == "0") {
            continue;
        }
        let env = fs::read(p.join("environ")).unwrap_or_default();
        if env.split(|b| *b == 0).any(|kv| kv.starts_with(b"ORCA_PANE_KEY=")) {
            continue; // Orca already reports this one
        }
        let cwd = fs::read_link(p.join("cwd")).ok();
        let dir = cwd.as_deref().and_then(Path::file_name).map(|d| d.to_string_lossy().into_owned());
        out.push(Agent {
            kind: comm.to_owned(),
            title: dir.unwrap_or_else(|| comm.to_owned()),
            project: "outside Orca".into(),
            activity: String::new(),
            since_ms: None,
            path: cwd.as_deref().map(|p| p.to_string_lossy().into_owned()),
            state: "running".into(),
            pane: None,
        });
    }
    out
}

/// Polls only while `active` (the Agents tab is on screen): each Orca query costs ~0.4s of CPU.
pub fn thread(tx: Sender<Ev>, active: Arc<AtomicBool>) {
    thread::spawn(move || loop {
        if !active.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(300));
            continue;
        }
        let mut list = orca(&["worktree", "ps"]).map(|v| parse(&v)).unwrap_or_default();
        list.extend(outside_orca());
        list.sort_by_key(|a| match a.state.as_str() {
            "done" => 2,
            "working" | "running" => 1,
            _ => 0, // anything else probably needs the user
        });
        if tx.send(Ev::Agents(list)).is_err() {
            return;
        }
        for _ in 0..13 {
            if !active.load(Ordering::Relaxed) {
                break;
            }
            thread::sleep(Duration::from_millis(300));
        }
    });
}

fn handle_of(pane: &str) -> Option<String> {
    let v = orca(&["terminal", "list"])?;
    v["result"]["terminals"].as_array()?.iter().find_map(|t| {
        let key = format!("{}:{}", t["tabId"].as_str()?, t["leafId"].as_str()?);
        (key == pane).then(|| t["handle"].as_str().map(str::to_owned))?
    })
}

pub fn focus(pane: String) {
    thread::spawn(move || match handle_of(&pane) {
        Some(h) if orca(&["terminal", "switch", "--terminal", &h]).is_some() => {}
        _ => eprintln!("could not switch to agent terminal {pane}"),
    });
}

/// Submits `text` as a prompt to the agent in `pane`. Blocking.
pub fn send(pane: &str, text: &str) -> Result<(), String> {
    let h = handle_of(pane).ok_or("Could not find this agent in Orca.")?;
    let v = run(&["terminal", "send", "--terminal", &h, "--text", text, "--enter"]).ok_or("Could not reach Orca.")?;
    if v["ok"] == true {
        Ok(())
    } else if v.to_string().contains("agent_prompt_blocked") {
        Err("This agent is showing a permission menu. Answer it in Orca first.".into())
    } else {
        Err(format!("Orca refused the message: {}", v["error"]))
    }
}

pub fn open_folder(path: String) {
    thread::spawn(move || {
        if !Path::new(&path).is_dir() {
            return eprintln!("not a folder: {path}");
        }
        match Command::new("xdg-open").arg(&path).status() {
            Ok(s) if s.success() => {}
            r => eprintln!("could not open {path}: {r:?}"),
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_orca_output() {
        let v = serde_json::json!({"result": {"worktrees": [{"repo": "app", "agents": [
            {"agentType": "claude", "state": "working", "conversationName": "Fix\nlogin", "paneKey": "t:l"},
            {"agentType": "codex", "state": "done", "conversationName": null, "prompt": "add tests"},
        ]}]}});
        let a = super::parse(&v);
        assert_eq!(a[0].title, "Fix login");
        assert_eq!((a[0].kind.as_str(), a[0].project.as_str(), a[0].state.as_str()), ("claude", "app", "working"));
        assert_eq!(a[1].activity, "add tests");
        assert_eq!(a[0].pane.as_deref(), Some("t:l"));
        assert_eq!((a[1].title.as_str(), a[1].pane.as_deref()), ("add tests", None));
        assert!(super::parse(&serde_json::json!({})).is_empty());
    }
}
