//! Running AI agents: Orca's own list, plus agent CLIs started in other terminals.
use crate::Ev;
use serde_json::Value;
use std::{
    collections::HashMap,
    fs,
    path::Path,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
        Arc,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, PartialEq, Debug)]
pub struct Agent {
    pub kind: String,
    pub title: String,
    pub project: String,
    pub activity: String,
    pub prompt: String,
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
            // Orca leaves `state` on "waiting" after a denied prompt, and sets it while an agent
            // is still working; `programStatus` is what knows whether the user is needed
            let state = match (s("state").unwrap_or("unknown"), a["programStatus"]["state"].as_str()) {
                (_, Some("blocked")) => "waiting",
                ("waiting", Some("working")) => "working",
                ("waiting", Some("idle" | "done")) => "done",
                (raw, _) => raw,
            };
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
                prompt: s("prompt").unwrap_or_default().to_owned(),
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
            prompt: String::new(),
            since_ms: None,
            path: cwd.as_deref().map(|p| p.to_string_lossy().into_owned()),
            state: "running".into(),
            pane: None,
        });
    }
    out
}

/// Each Orca query costs ~0.4s of CPU: every 4s while the list is on screen,
/// every 10s for alerts, and not at all when neither is wanted.
pub fn thread(tx: Sender<Ev>, visible: Arc<AtomicBool>, alerts: Arc<AtomicBool>) {
    thread::spawn(move || {
        let mut last: Option<Instant> = None;
        let mut was_visible = false;
        loop {
            let v = visible.load(Ordering::Relaxed);
            let every = if v {
                Some(Duration::from_secs(4))
            } else {
                alerts.load(Ordering::Relaxed).then_some(Duration::from_secs(10))
            };
            let due = every.is_some_and(|e| (v && !was_visible) || last.is_none_or(|t| t.elapsed() >= e));
            was_visible = v;
            if due {
                last = Some(Instant::now());
                // a failed query sends nothing: an empty list would look like every agent ended
                if let Some(reply) = orca(&["worktree", "ps"]) {
                    let mut list = parse(&reply);
                    if v {
                        list.extend(outside_orca());
                    }
                    list.sort_by_key(|a| match a.state.as_str() {
                        "done" => 2,
                        "working" | "running" => 1,
                        _ => 0, // anything else probably needs the user
                    });
                    if tx.send(Ev::Agents(list)).is_err() {
                        return;
                    }
                } else if v && tx.send(Ev::Agents(outside_orca())).is_err() {
                    return;
                }
            }
            thread::sleep(Duration::from_millis(300));
        }
    });
}

/// (agent, message, color) for every agent that just finished or started waiting.
pub fn changes(before: &HashMap<String, (String, Option<i64>)>, now: &[Agent]) -> Vec<(Agent, &'static str, u32)> {
    let mut out = Vec::new();
    for a in now {
        let Some(pane) = &a.pane else { continue };
        let old = before.get(pane).map(|o| o.0.as_str());
        // a short turn can start and end between two polls: done again, but since a new time
        let done_again = before.get(pane).is_some_and(|o| o.0 == "done" && o.1 != a.since_ms);
        match (old, a.state.as_str()) {
            (o, "waiting" | "blocked") if o != Some(a.state.as_str()) => out.push((a.clone(), "Needs you", 0xFF9F0A)),
            (o, "done") if matches!(o, Some("working" | "waiting" | "blocked")) || done_again => out.push((a.clone(), "Finished", 0x34C759)),
            _ => {}
        }
    }
    out
}

fn screen(handle: &str) -> Option<Vec<String>> {
    let v = orca(&["terminal", "read", "--terminal", handle, "--screen"])?;
    let t = &v["result"]["terminal"];
    // without a rendered screen we get repaint fragments, which must never back an Allow button
    if t["source"] != "screen" {
        return None;
    }
    Some(t["tail"].as_array()?.iter().filter_map(|l| l.as_str().map(str::to_owned)).collect())
}

fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.chars().count() >= 20 && t.chars().all(|c| c == '─')
}

/// The text of a Claude Code permission prompt, only if the whole box is on screen
/// and option 1 is a plain "Yes". Anything else returns None.
fn parse_permission(lines: &[String]) -> Option<String> {
    let opt = |l: &str| l.trim().trim_start_matches('❯').trim().to_owned();
    let yes = lines.iter().rposition(|l| opt(l) == "1. Yes")?;
    if !lines[yes + 1..].iter().any(|l| opt(l).split_once(". ").is_some_and(|(n, r)| n.parse::<u8>().is_ok() && r.starts_with("No"))) {
        return None;
    }
    let top = lines[..yes].iter().rposition(|l| is_rule(l))?;
    let body: Vec<&str> = lines[top + 1..yes]
        .iter()
        .map(|l| l.trim_end())
        .filter(|l| !l.trim().is_empty() && !l.trim().chars().all(|c| c == '╌'))
        .map(|l| l.trim_start().trim_start_matches('│').trim_start())
        .collect();
    if !body.iter().any(|l| l.starts_with("Do you want")) {
        return None;
    }
    Some(body.join("\n"))
}

pub enum Content {
    Reply(String),
    Permission(String),
    Note(String),
}

/// What to show when an agent card is opened. Blocking.
pub fn inspect(a: &Agent) -> Content {
    let Some(pane) = &a.pane else { return Content::Note("This agent is not running in Orca.".into()) };
    let Some(h) = handle_of(pane) else { return Content::Note("Could not find this agent's terminal in Orca.".into()) };
    let waiting = matches!(a.state.as_str(), "waiting" | "blocked");
    if !waiting && a.kind == "claude" {
        if let Some(t) = a.path.as_deref().and_then(|p| claude_reply(p, &a.prompt)) {
            return Content::Reply(t);
        }
    }
    let Some(lines) = screen(&h) else { return Content::Note("Could not read this terminal. Open it in Orca.".into()) };
    if waiting {
        return match parse_permission(&lines) {
            Some(p) => Content::Permission(p),
            None => Content::Note("This agent is waiting for you, but it isn't a simple Yes / No I can show safely. Open it in Orca to answer.".into()),
        };
    }
    let shown: Vec<&str> = lines.iter().map(|l| l.trim_end()).filter(|l| !l.is_empty() && !is_rule(l)).collect();
    Content::Reply(shown.join("\n"))
}

fn claude_reply(cwd: &str, prompt: &str) -> Option<String> {
    let needle: String = prompt.chars().take(60).take_while(|c| !matches!(c, '"' | '\\' | '\n')).collect();
    if needle.trim().is_empty() {
        return None;
    }
    let slug: String = cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let dir = Path::new(&std::env::var("HOME").ok()?).join(".claude/projects").join(slug);
    let mut files: Vec<_> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort();
    for (_, path) in files.into_iter().rev().take(6) {
        let Ok(text) = fs::read_to_string(&path) else { continue };
        if text.contains(&needle) {
            return last_reply(&text, &needle);
        }
    }
    None
}

/// Last assistant text that comes after the last mention of the prompt.
fn last_reply(jsonl: &str, needle: &str) -> Option<String> {
    let from = jsonl.rfind(needle)?;
    jsonl[from..].lines().rev().find_map(|line| {
        let v: Value = serde_json::from_str(line).ok()?;
        if v["type"] != "assistant" || v["isSidechain"] == true {
            return None;
        }
        let parts: Vec<&str> = v["message"]["content"].as_array()?.iter().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str()).collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    })
}

/// Allows or denies the prompt the user was shown, and nothing else. Blocking.
pub fn answer(pane: &str, shown: &str, allow: bool) -> Result<(), String> {
    let h = handle_of(pane).ok_or("Could not find this agent in Orca.")?;
    let now = screen(&h).and_then(|l| parse_permission(&l));
    if now.as_deref() != Some(shown) {
        return Err("The question on that terminal changed, so I didn't press anything. Open it again to see the new one.".into());
    }
    let key = if allow { "1" } else { "\u{1b}" };
    orca(&["terminal", "send", "--terminal", &h, "--text", key]).map(|_| ()).ok_or("Orca did not accept the answer.".into())
}

#[derive(Clone)]
pub struct Repo {
    pub id: String,
    pub name: String,
}

pub fn repos() -> Vec<Repo> {
    let Some(v) = orca(&["repo", "list"]) else { return vec![] };
    v["result"]["repos"].as_array().into_iter().flatten()
        .filter_map(|r| Some(Repo { id: r["id"].as_str()?.to_owned(), name: r["displayName"].as_str()?.to_owned() }))
        .collect()
}

fn worktree_name(prompt: &str, stamp: u64) -> String {
    let words: Vec<String> = prompt
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(4)
        .map(str::to_ascii_lowercase)
        .collect();
    let base = if words.is_empty() { "voice-task".into() } else { words.join("-") };
    format!("{}-{:05}", base.chars().take(40).collect::<String>(), stamp % 100_000)
}

/// Starts Claude on `prompt` in a new Orca worktree of `repo`. Blocking.
pub fn create(repo: &str, prompt: &str) -> Result<(), String> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (sel, name) = (format!("id:{repo}"), worktree_name(prompt, stamp));
    let v = run(&["worktree", "create", "--repo", &sel, "--name", &name, "--agent", "claude", "--prompt", prompt, "--no-parent"])
        .ok_or("Could not reach Orca. Check Orca before trying again: the agent may have started.")?;
    if v["ok"] == true { Ok(()) } else { Err(format!("Orca could not start the agent: {}", v["error"])) }
}

#[derive(Clone)]
pub struct Limit {
    pub provider: String,
    pub label: String,
    pub used: f32,
    pub resets: String,
}

fn parse_limits(v: &Value) -> Vec<Limit> {
    let mut out = Vec::new();
    for (provider, name) in [("claude", "Claude"), ("codex", "Codex")] {
        for (key, fallback) in [("session", "session"), ("weekly", "weekly")] {
            let w = &v["result"]["rateLimits"][provider][key];
            let Some(used) = w["usedPercent"].as_f64() else { continue };
            let window = match w["windowMinutes"].as_i64() {
                Some(300) => "5 hours",
                Some(10080) => "this week",
                _ => fallback,
            };
            out.push(Limit { provider: provider.into(), label: format!("{name}, {window}"), used: used as f32, resets: w["resetDescription"].as_str().unwrap_or("").to_owned() });
        }
    }
    out
}

/// Refreshes the Usage tab, only while it is on screen.
pub fn usage_thread(tx: Sender<Ev>, visible: Arc<AtomicBool>) {
    thread::spawn(move || {
        let mut last: Option<Instant> = None;
        loop {
            if visible.load(Ordering::Relaxed) && last.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
                last = Some(Instant::now());
                if let Some(v) = orca(&["account", "list"]) {
                    if tx.send(Ev::Usage(parse_limits(&v))).is_err() {
                        return;
                    }
                }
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
    fn lines(s: &str) -> Vec<String> {
        s.lines().map(str::to_owned).collect()
    }

    // captured from Claude Code 2.1.351 through `orca terminal read --screen`
    const PROMPT: &str = "● Fetching headers
────────────────────────────────────────────────────
 Bash command
 Fetch example.com headers
╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
 │ curl -sI https://example.com -o /home/u/scratchpad/probe-hea
 │ ders.txt
╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌╌
 Do you want to proceed?
 ❯ 1. Yes
   2. Yes, and don’t ask again for: curl *
   3. Yes, and switch to auto mode
   4. No
 tab to amend · esc to cancel";

    #[test]
    fn permission_prompts() {
        let p = super::parse_permission(&lines(PROMPT)).unwrap();
        assert_eq!(p, "Bash command\nFetch example.com headers\ncurl -sI https://example.com -o /home/u/scratchpad/probe-hea\nders.txt\nDo you want to proceed?");
        // box scrolled off the top: the command is not fully visible
        let cut = PROMPT.split_once(" Bash command").unwrap().1;
        assert_eq!(super::parse_permission(&lines(cut)), None);
        // other menus must not get an Allow button
        assert_eq!(super::parse_permission(&lines("──────────────────────────\n Allow external imports?\n ❯ No, disable\n   Yes, allow")), None);
        assert_eq!(super::parse_permission(&lines(&PROMPT.replace("1. Yes\n", "1. Yes, always\n"))), None);
    }

    #[test]
    fn only_blocked_agents_need_the_user() {
        let state = |state: &str, program: &str| {
            let v = serde_json::json!({"result": {"worktrees": [{"agents": [{"state": state, "programStatus": {"state": program}}]}]}});
            super::parse(&v)[0].state.clone()
        };
        assert_eq!(state("waiting", "blocked"), "waiting");
        assert_eq!(state("waiting", "working"), "working");
        assert_eq!(state("waiting", "idle"), "done");
        assert_eq!(state("working", "working"), "working");
    }

    #[test]
    fn alerts_on_transitions_only() {
        let v = serde_json::json!({"result": {"worktrees": [{"repo": "app", "agents": [
            {"state": "done", "paneKey": "a"}, {"state": "waiting", "paneKey": "b"}, {"state": "done", "paneKey": "c"}, {"state": "done", "paneKey": "d", "stateStartedAt": 2},
        ]}]}});
        let now = super::parse(&v);
        let before = [("a", "working", None), ("b", "working", None), ("c", "done", None), ("d", "done", Some(1))].map(|(k, s, t)| (k.to_owned(), (s.to_owned(), t))).into();
        let got: Vec<_> = super::changes(&before, &now).into_iter().map(|c| (c.0.pane.unwrap(), c.1)).collect();
        assert_eq!(got, [("a".to_owned(), "Finished"), ("b".to_owned(), "Needs you"), ("d".to_owned(), "Finished")]);
    }

    #[test]
    fn reply_usage_and_names() {
        let t = "{\"type\":\"user\",\"message\":{\"content\":\"fix login\"}}
{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"Fixed it.\"}]}}
{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\"}]}}";
        assert_eq!(super::last_reply(t, "fix login").as_deref(), Some("Fixed it."));
        let u = serde_json::json!({"result": {"rateLimits": {"claude": {"session": {"usedPercent": 29, "windowMinutes": 300}, "weekly": null}}}});
        let l = super::parse_limits(&u);
        assert_eq!((l.len(), l[0].label.as_str(), l[0].used), (1, "Claude, 5 hours", 29.0));
        assert_eq!(super::worktree_name("Fix the login page, please!", 1234), "fix-the-login-page-01234");
        assert_eq!(super::worktree_name("--- ção", 7), "o-00007");
    }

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
