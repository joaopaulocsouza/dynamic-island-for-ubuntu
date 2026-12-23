//! Dynamic Island for Ubuntu. An override-redirect X11 window (runs through XWayland on
//! GNOME, which gives Wayland clients no way to position themselves or stay on top).
mod agents;
mod claude;
mod clipboard;
mod config;
mod data;
mod shortcut;
mod timer;
mod ui;
mod voice;
mod wake;

use std::{
    collections::HashMap,
    error::Error,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use tiny_skia::Pixmap;
use claude::Mode;
use ui::{Alert, Ask, Detail, DetailKind, Hit, Tab, View, MAX_H, MAX_W, PAD, TABS};
use x11rb::{
    connection::Connection,
    protocol::{
        shape::{ConnectionExt as _, SK, SO},
        xproto::*,
        Event,
    },
    wrapper::ConnectionExt as _,
};

pub enum Ev {
    X(Event),
    Media(Option<data::Media>),
    Stats(data::Stats),
    Volume(f32, bool),
    Agents(Vec<agents::Agent>),
    Voice(u64, voice::Outcome),
    Detail(u64, agents::Content),
    Answered(u64, Result<(), String>),
    Repos(Vec<agents::Repo>),
    Usage(Vec<agents::Limit>),
    Clip(String),
    Asked(Mode, Result<String, String>),
    VoiceKey,
}

struct App {
    cfg: config::Config,
    ui: ui::Ui,
    tx: Sender<Ev>,
    cmd_tx: Sender<data::Cmd>,
    media: Option<data::Media>,
    stats: data::Stats,
    battery: Option<(u8, bool)>,
    volume: Option<(f32, bool, Instant)>,
    agents: Vec<agents::Agent>,
    /// last known state per Orca pane, to notice transitions; None until the first poll
    states: Option<HashMap<String, (String, Option<i64>)>>,
    alert: Option<(Alert, Instant)>,
    detail: Option<Detail>,
    repos: Option<Vec<agents::Repo>>,
    choices: Vec<(String, String)>,
    clips: Vec<String>,
    timer: timer::Timer,
    usage: Vec<agents::Limit>,
    /// Chat, Research and Plan, indexed by Mode
    asks: [Ask; 3],
    talk: Option<voice::Session>,
    next_id: u64,
    expanded: bool,
    inside: bool,
    leave_at: Option<Instant>,
    tab: usize,
    page: usize,
    hover: Option<Hit>,
    start: Instant,
    dirty: bool,
}

fn tab_index(t: Tab) -> usize {
    TABS.iter().position(|x| *x == t).unwrap_or(0)
}

impl App {
    fn view(&self) -> View<'_> {
        View {
            cfg: &self.cfg,
            media: self.media.as_ref(),
            stats: &self.stats,
            agents: &self.agents,
            voice: self.talk.as_ref(),
            detail: self.detail.as_ref(),
            alert: self.alert.as_ref().map(|a| &a.0),
            repos: self.repos.as_deref(),
            choices: &self.choices,
            clips: &self.clips,
            timer: &self.timer,
            usage: &self.usage,
            ask: self.ask_mode().map(|m| &self.asks[m as usize]),
            page: self.page,
            hover: self.hover,
            battery: self.battery,
            volume: self.volume.map(|v| (v.0, v.1)),
            expanded: self.expanded,
            tab: self.tab,
            now: chrono::Local::now(),
            t: self.start.elapsed().as_secs_f32(),
        }
    }

    fn ask_mode(&self) -> Option<Mode> {
        match TABS[self.tab] {
            Tab::Chat => Some(Mode::Chat),
            Tab::Research => Some(Mode::Research),
            Tab::Plan => Some(Mode::Plan),
            _ => None,
        }
    }

    fn send_ask(&mut self, mode: Mode, text: String) {
        let a = &mut self.asks[mode as usize];
        // shortcut: only the last 10 messages are sent; raise it if long chats lose context
        if a.history.len() > 10 {
            a.history.drain(..a.history.len() - 10);
        }
        // the API wants the conversation to start with the user
        while a.history.first().is_some_and(|m| !m.0) {
            a.history.remove(0);
        }
        a.history.push((true, text.clone()));
        a.prompt = text;
        a.busy = true;
        a.lines.clear();
        let (history, tx) = (a.history.clone(), self.tx.clone());
        thread::spawn(move || drop(tx.send(Ev::Asked(mode, claude::ask(mode, &history)))));
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn talk_to(&mut self, target: voice::Target) {
        let id = self.id();
        self.detail = None;
        self.repos = None;
        self.page = 0;
        self.choices.clear();
        self.talk = Some(voice::Session::start(target, id));
    }

    fn end_talk(&mut self) {
        if let Some(t) = self.talk.take() {
            t.cancel();
        }
        self.page = 0;
        // opened from the keyboard: nobody will send a LeaveNotify to close it
        if !self.inside {
            self.leave_at = Some(Instant::now() + Duration::from_millis(800));
        }
    }

    fn fill_choices(&mut self) {
        self.choices = self
            .agents
            .iter()
            .filter(|a| !matches!(a.state.as_str(), "waiting" | "blocked"))
            .filter_map(|a| Some((a.pane.clone()?, format!("{}  ·  {}", a.title, a.project))))
            .collect();
    }

    fn open_detail(&mut self, pane: &str) {
        self.tab = tab_index(Tab::Agents);
        let Some(agent) = self.agents.iter().find(|a| a.pane.as_deref() == Some(pane)).cloned() else { return };
        let id = self.id();
        self.repos = None;
        self.detail = Some(Detail {
            id,
            pane: pane.to_owned(),
            title: agent.title.clone(),
            kind: DetailKind::Loading,
            text: String::new(),
            lines: vec![],
            scroll: 0,
            seen_end: false,
        });
        let tx = self.tx.clone();
        thread::spawn(move || drop(tx.send(Ev::Detail(id, agents::inspect(&agent)))));
    }

    fn answer(&mut self, allow: bool) {
        let Some(d) = self.detail.as_mut().filter(|d| matches!(d.kind, DetailKind::Permission)) else { return };
        if allow && !d.seen_end {
            return;
        }
        let (id, pane, shown, tx) = (d.id, d.pane.clone(), d.text.clone(), self.tx.clone());
        d.kind = DetailKind::Answering;
        thread::spawn(move || drop(tx.send(Ev::Answered(id, agents::answer(&pane, &shown, allow)))));
    }

    fn open_alert(&mut self) {
        let Some((alert, _)) = self.alert.take() else { return };
        self.expanded = true;
        match alert.pane {
            Some(pane) if self.talk.is_none() => self.open_detail(&pane),
            Some(_) => {}
            None => self.tab = tab_index(Tab::Timer),
        }
    }

    fn close(&mut self) {
        self.expanded = false;
        self.detail = None;
        self.repos = None;
        self.page = 0;
    }

    fn click(&mut self, hit: Hit, x: f32) {
        let send = |c| drop(self.cmd_tx.send(c));
        match hit {
            Hit::Tab(i) => {
                self.tab = i;
                self.page = 0;
            }
            Hit::Previous => send(data::Cmd::Previous),
            Hit::PlayPause => send(data::Cmd::PlayPause),
            Hit::Next => send(data::Cmd::Next),
            Hit::Seek => send(data::Cmd::Seek((x - ui::SEEK_X) / ui::SEEK_W)),
            Hit::Toggle(i) => {
                ui::toggle(&mut self.cfg, i);
                self.cfg.save();
                if !self.cfg.volume_popup {
                    self.volume = None;
                }
                if !self.cfg.clipboard {
                    self.clips.clear();
                }
            }
            Hit::Agent(i) => {
                if let Some(pane) = self.agents[i].pane.clone() {
                    self.open_detail(&pane);
                }
            }
            Hit::Folder(i) => {
                if let Some(path) = self.agents[i].path.clone() {
                    agents::open_folder(path);
                    self.close();
                }
            }
            Hit::Mic(i) => {
                let a = &self.agents[i];
                if let Some(pane) = a.pane.clone() {
                    let title = a.title.clone();
                    self.talk_to(voice::Target::Agent { pane, title });
                }
            }
            Hit::Page => {
                let pages = if self.tab == tab_index(Tab::Clipboard) {
                    ui::pages_of(self.clips.len())
                } else if self.talk.is_some() {
                    ui::pages_of(self.choices.len())
                } else if let Some(r) = &self.repos {
                    ui::pages_of(r.len())
                } else {
                    ui::pages(self.agents.len())
                };
                self.page = (self.page + 1) % pages;
            }
            Hit::NewAgent => {
                self.page = 0;
                self.repos = Some(vec![]);
                let tx = self.tx.clone();
                thread::spawn(move || drop(tx.send(Ev::Repos(agents::repos()))));
            }
            Hit::Row(i) => {
                if self.tab == tab_index(Tab::Clipboard) {
                    if let Some(text) = self.clips.get(i).cloned() {
                        clipboard::copy(text);
                        self.close();
                    }
                } else if let Some(t) = &mut self.talk {
                    if let Some((pane, title)) = self.choices.get(i).cloned() {
                        t.choose(pane, title);
                        self.page = 0;
                    }
                } else if let Some(r) = self.repos.as_ref().and_then(|r| r.get(i)).cloned() {
                    self.talk_to(voice::Target::New { repo: r.id, name: r.name });
                }
            }
            Hit::Back => {
                self.detail = None;
                self.repos = None;
                self.page = 0;
            }
            Hit::Allow => self.answer(true),
            Hit::Deny => self.answer(false),
            Hit::ScrollDown => {
                if let Some(d) = &mut self.detail {
                    d.scroll_by(8);
                }
            }
            Hit::Focus => {
                if let Some(d) = &self.detail {
                    agents::focus(d.pane.clone());
                    self.close();
                }
            }
            Hit::Reply => {
                if let Some(d) = &self.detail {
                    let (pane, title) = (d.pane.clone(), d.title.clone());
                    self.talk_to(voice::Target::Agent { pane, title });
                }
            }
            Hit::ClipClear => {
                self.clips.clear();
                self.page = 0;
            }
            Hit::Preset(m) => self.timer = timer::Timer::new(m),
            Hit::TimerToggle => self.timer.toggle(Instant::now()),
            Hit::TimerReset => self.timer.reset(),
            Hit::VoiceCancel => self.end_talk(),
            Hit::VoiceRetry => {
                if let Some(t) = &mut self.talk {
                    t.retry();
                }
            }
            Hit::VoiceConfirm => {
                if let Some((mode, text)) = self.talk.as_ref().and_then(|t| t.ask_text()) {
                    self.end_talk();
                    self.send_ask(mode, text);
                } else {
                    let tx = self.tx.clone();
                    if self.talk.as_mut().is_some_and(|t| !t.confirm(&tx)) {
                        self.end_talk();
                    }
                }
            }
            Hit::AskMic => {
                if let Some(m) = self.ask_mode() {
                    self.talk_to(voice::Target::Ask(m));
                }
            }
            Hit::AskClear => {
                if let Some(m) = self.ask_mode() {
                    self.asks[m as usize] = Ask::default();
                }
            }
            Hit::AskScroll => {
                if let Some(m) = self.ask_mode() {
                    self.asks[m as usize].scroll_page();
                }
            }
        }
    }

    fn on_agents(&mut self, list: Vec<agents::Agent>) {
        if let (Some(before), true) = (&self.states, self.cfg.agent_alerts) {
            // one alert at a time; "needs you" beats "finished"
            let mut found = agents::changes(before, &list);
            found.sort_by_key(|c| c.1 != "Needs you");
            if let Some((a, what, color)) = found.into_iter().next() {
                let secs = if what == "Needs you" { 15 } else { 6 };
                let alert = Alert {
                    pane: a.pane,
                    kind: a.kind,
                    title: a.title,
                    message: format!("{what}  ·  {}", a.project),
                    color,
                };
                self.alert = Some((alert, Instant::now() + Duration::from_secs(secs)));
            }
        }
        // merge, so a failed Orca query doesn't make every agent look new next time
        let states = self.states.get_or_insert_with(HashMap::new);
        for a in &list {
            if let Some(p) = &a.pane {
                states.insert(p.clone(), (a.state.clone(), a.since_ms));
            }
        }
        self.dirty |= list != self.agents;
        self.agents = list;
        self.page = if self.tab == tab_index(Tab::Agents) && !(self.talk.is_some() || self.repos.is_some()) {
            self.page.min(ui::pages(self.agents.len()) - 1)
        } else {
            self.page
        };
    }

    fn handle(&mut self, ev: Ev, win_w: u16) {
        let local = |x: i16, y: i16| (x as f32 - (win_w as f32 - MAX_W) / 2.0, y as f32 - PAD);
        match ev {
            Ev::Media(m) => {
                self.media = m;
                self.dirty = true;
            }
            Ev::Stats(s) => {
                self.stats = s;
                self.dirty = true;
            }
            Ev::Agents(list) => self.on_agents(list),
            Ev::Usage(u) => {
                self.usage = u;
                self.dirty = true;
            }
            Ev::Repos(r) => {
                if self.repos.is_some() {
                    self.repos = Some(r);
                    self.dirty = true;
                }
            }
            Ev::Asked(mode, result) => {
                let a = &mut self.asks[mode as usize];
                a.busy = false;
                match result {
                    Ok(text) => {
                        a.show(&self.ui, &text);
                        a.history.push((false, text));
                    }
                    Err(e) => {
                        a.history.pop();
                        a.show(&self.ui, &e);
                    }
                }
                self.dirty = true;
            }
            Ev::Clip(text) => {
                if self.cfg.clipboard {
                    clipboard::remember(&mut self.clips, text);
                    self.dirty = true;
                }
            }
            Ev::Volume(v, muted) => {
                if self.cfg.volume_popup {
                    self.volume = Some((v, muted, Instant::now() + Duration::from_millis(1500)));
                    self.dirty = true;
                }
            }
            Ev::Voice(id, outcome) => {
                if let Some(t) = &mut self.talk {
                    t.finish(id, outcome);
                    self.dirty = true;
                }
            }
            Ev::Detail(id, content) => {
                if let Some(d) = self.detail.as_mut().filter(|d| d.id == id) {
                    let (kind, text) = match content {
                        agents::Content::Reply(t) => (DetailKind::Reply, t),
                        agents::Content::Permission(t) => (DetailKind::Permission, t),
                        agents::Content::Note(t) => (DetailKind::Note, t),
                    };
                    d.set(&self.ui, kind, text);
                    self.dirty = true;
                }
            }
            Ev::Answered(id, result) => {
                if let Some(d) = self.detail.as_mut().filter(|d| d.id == id) {
                    let text = result.map_or_else(|e| e, |_| "Done, your answer was sent.".into());
                    d.set(&self.ui, DetailKind::Note, text);
                    self.dirty = true;
                }
            }
            Ev::VoiceKey => {
                self.dirty = true;
                match self.talk.as_ref().map(|t| matches!(t.stage, voice::Stage::Recording { .. })) {
                    Some(true) => self.click(Hit::VoiceConfirm, 0.0),
                    Some(false) => {}
                    None => {
                        self.alert = None;
                        self.expanded = true;
                        self.leave_at = None;
                        self.tab = tab_index(Tab::Agents);
                        self.talk_to(voice::Target::Unset);
                    }
                }
            }
            Ev::X(Event::Expose(_)) => self.dirty = true,
            Ev::X(Event::EnterNotify(_)) => {
                self.inside = true;
                self.leave_at = None;
                if self.cfg.expand_on_hover && !self.expanded {
                    self.dirty = true;
                    if self.alert.is_some() {
                        self.open_alert();
                    } else {
                        self.expanded = true;
                    }
                }
            }
            Ev::X(Event::MotionNotify(e)) => {
                let (x, y) = local(e.event_x, e.event_y);
                let h = ui::hit(&self.view(), x, y);
                self.dirty |= h != self.hover;
                self.hover = h;
            }
            Ev::X(Event::LeaveNotify(_)) => {
                self.inside = false;
                self.dirty |= self.hover.take().is_some();
                // stay open while a voice message is in progress
                if self.expanded && self.talk.is_none() {
                    self.leave_at = Some(Instant::now() + Duration::from_millis(350));
                }
            }
            Ev::X(Event::ButtonPress(b)) => {
                self.dirty = true;
                if !self.expanded {
                    if b.detail == 1 {
                        if self.alert.is_some() {
                            self.open_alert();
                        } else {
                            self.expanded = true;
                        }
                    }
                } else if b.detail == 4 || b.detail == 5 {
                    let up = b.detail == 4;
                    if let Some(d) = &mut self.detail {
                        d.scroll_by(if up { -3 } else { 3 });
                    } else if self.talk.is_none() && self.repos.is_none() {
                        let step = if up { TABS.len() - 1 } else { 1 };
                        self.tab = (self.tab + step) % TABS.len();
                        self.page = 0;
                    }
                } else if b.detail == 1 {
                    let (x, y) = local(b.event_x, b.event_y);
                    if let Some(h) = ui::hit(&self.view(), x, y) {
                        self.click(h, x);
                    }
                }
            }
            Ev::X(_) => {}
        }
    }

    fn tick(&mut self, now: Instant) {
        if let Some(t) = self.talk.as_mut().filter(|t| t.timed_out()) {
            t.confirm(&self.tx);
            self.dirty = true;
        }
        if let Some(t) = &self.talk {
            self.dirty |= matches!(t.stage, voice::Stage::Recording { .. });
            if matches!(t.stage, voice::Stage::Pick(_)) && self.choices.is_empty() {
                self.fill_choices();
                self.dirty |= !self.choices.is_empty();
            }
        }
        if self.timer.finished(now) {
            let alert = Alert { pane: None, kind: String::new(), title: "Time's up!".into(), message: "Your focus timer finished".into(), color: 0x34C759 };
            self.alert = Some((alert, now + Duration::from_secs(15)));
            self.dirty = true;
        }
        if self.alert.as_ref().is_some_and(|a| now >= a.1) {
            self.alert = None;
            self.dirty = true;
        }
        if self.leave_at.is_some_and(|t| now >= t) {
            self.leave_at = None;
            if self.talk.is_none() {
                self.close();
                self.dirty = true;
            }
        }
        if self.volume.is_some_and(|v| now >= v.2) {
            self.volume = None;
            self.dirty = true;
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    match std::env::args().nth(1).as_deref() {
        Some("--voice") => return shortcut::trigger(),
        Some("--install-shortcut") => return shortcut::install(),
        Some(other) => return Err(format!("unknown option {other} (try --voice or --install-shortcut)").into()),
        None => {}
    }
    let ui = ui::Ui::new()?;
    let (tx, rx) = mpsc::channel();
    shortcut::listen(tx.clone())?;

    let (conn, screen_num) =
        x11rb::connect(None).map_err(|e| format!("cannot connect to X11/XWayland: {e}"))?;
    let conn = Arc::new(conn);
    let screen = conn.setup().roots[screen_num].clone();
    let visual = screen
        .allowed_depths
        .iter()
        .filter(|d| d.depth == 32)
        .flat_map(|d| &d.visuals)
        .find(|v| v.class == VisualClass::TRUE_COLOR)
        .ok_or("the X server has no 32-bit visual")?
        .visual_id;

    let cfg = config::Config::load();
    let (win_w, win_h) = ((MAX_W + 2.0 * PAD) as u16, (MAX_H + 2.0 * PAD) as u16);
    let wx = (screen.width_in_pixels as i32 - win_w as i32) / 2 + cfg.offset_x;
    let wy = cfg.offset_y - PAD as i32;

    let colormap = conn.generate_id()?;
    conn.create_colormap(ColormapAlloc::NONE, colormap, screen.root, visual)?;
    let win = conn.generate_id()?;
    conn.create_window(
        32,
        win,
        screen.root,
        wx as i16,
        wy as i16,
        win_w,
        win_h,
        0,
        WindowClass::INPUT_OUTPUT,
        visual,
        &CreateWindowAux::new()
            .background_pixel(0)
            .border_pixel(0)
            .colormap(colormap)
            .override_redirect(1)
            .event_mask(
                EventMask::EXPOSURE
                    | EventMask::BUTTON_PRESS
                    | EventMask::ENTER_WINDOW
                    | EventMask::LEAVE_WINDOW
                    | EventMask::POINTER_MOTION,
            ),
    )?;
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, b"Dynamic Island")?;
    let gc = conn.generate_id()?;
    conn.create_gc(gc, win, &CreateGCAux::new())?;
    conn.map_window(win)?;
    conn.flush()?;

    let (cmd_tx, cmd_rx) = mpsc::channel();
    let want_art = Arc::new(AtomicBool::new(cfg.album_art));
    let stats_on = Arc::new(AtomicBool::new(false));
    let agents_on = Arc::new(AtomicBool::new(false));
    let alerts_on = Arc::new(AtomicBool::new(cfg.agent_alerts));
    let usage_on = Arc::new(AtomicBool::new(false));
    let clip_on = Arc::new(AtomicBool::new(cfg.clipboard));
    data::media_thread(tx.clone(), cmd_rx, want_art.clone());
    data::volume_thread(tx.clone());
    data::stats_thread(tx.clone(), stats_on.clone());
    agents::thread(tx.clone(), agents_on.clone(), alerts_on.clone());
    agents::usage_thread(tx.clone(), usage_on.clone());
    clipboard::thread(tx.clone(), clip_on.clone());
    let wake_on = Arc::new(AtomicBool::new(false));
    // always started: it sleeps until the Settings toggle (or the config) turns the wake word on
    wake::thread(tx.clone(), wake_on.clone(), cfg.wake_phrase.clone());
    {
        let conn = conn.clone();
        let tx = tx.clone();
        thread::spawn(move || {
            while let Ok(e) = conn.wait_for_event() {
                if tx.send(Ev::X(e)).is_err() {
                    return;
                }
            }
            eprintln!("lost connection to the X server");
            std::process::exit(1);
        });
    }

    let mut app = App {
        cfg,
        ui,
        tx,
        cmd_tx,
        media: None,
        stats: Default::default(),
        battery: data::battery(),
        volume: None,
        agents: vec![],
        states: None,
        alert: None,
        detail: None,
        repos: None,
        choices: vec![],
        clips: vec![],
        timer: timer::Timer::new(25),
        usage: vec![],
        asks: Default::default(),
        talk: None,
        next_id: 0,
        expanded: false,
        inside: false,
        leave_at: None,
        tab: 0,
        page: 0,
        hover: None,
        start: Instant::now(),
        dirty: true,
    };

    let mut px = Pixmap::new(win_w as u32, win_h as u32).ok_or("cannot allocate the frame buffer")?;
    let mut battery_at = Instant::now();
    let mut last_frame = Instant::now();
    let (mut w, mut h, mut vw, mut vh) = (90.0f32, 36.0f32, 0.0f32, 0.0f32);
    let mut last_text = String::new();
    let mut input_rect = (0i16, 0i16, 0u16, 0u16);
    let mut animating = false;
    let mut was_expanded = false;

    loop {
        let playing = app.media.as_ref().is_some_and(|m| m.playing);
        let equalizing = playing && app.cfg.equalizer && !app.expanded && app.volume.is_none() && app.alert.is_none() && !app.timer.running();
        let frame = Duration::from_secs_f32(1.0 / app.cfg.fps as f32);
        let mut wait = if animating {
            frame.saturating_sub(last_frame.elapsed())
        } else if equalizing {
            Duration::from_millis(1000 / 15)
        } else if app.timer.running() {
            Duration::from_millis(250)
        } else if app.expanded && playing && TABS[app.tab] == Tab::Media {
            Duration::from_millis(500)
        } else {
            Duration::from_secs(1)
        };
        for t in [app.leave_at, app.volume.map(|v| v.2), app.alert.as_ref().map(|a| a.1)].into_iter().flatten() {
            wait = wait.min(t.saturating_duration_since(Instant::now()));
        }

        let mut next = rx.recv_timeout(wait).ok();
        while let Some(ev) = next {
            app.handle(ev, win_w);
            next = rx.try_recv().ok();
        }

        let now = Instant::now();
        app.tick(now);
        if battery_at.elapsed() > Duration::from_secs(30) {
            battery_at = now;
            let b = data::battery();
            app.dirty |= b != app.battery;
            app.battery = b;
        }
        let on = |t: Tab| app.expanded && TABS[app.tab] == t;
        stats_on.store(on(Tab::System), Ordering::Relaxed);
        agents_on.store(on(Tab::Agents), Ordering::Relaxed);
        usage_on.store(on(Tab::Usage), Ordering::Relaxed);
        alerts_on.store(app.cfg.agent_alerts, Ordering::Relaxed);
        clip_on.store(app.cfg.clipboard, Ordering::Relaxed);
        wake_on.store(app.cfg.wake_word && app.talk.is_none(), Ordering::Relaxed);
        want_art.store(app.cfg.album_art, Ordering::Relaxed);
        if app.expanded && !was_expanded {
            conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
        }
        was_expanded = app.expanded;
        if app.alert.is_some() && app.dirty {
            conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
        }

        let view = app.view();
        let mut text = ui::clock_text(&view);
        if app.timer.running() {
            text += &app.timer.text();
        }
        let mut dirty = app.dirty
            || text != last_text
            || equalizing
            || (playing && app.expanded && TABS[app.tab] == Tab::Media);
        last_text = text;

        let (tw, th) = ui::target_size(&view);
        if (w, h) != (tw, th) {
            if app.cfg.animations {
                // damped spring; dt is capped so a long idle sleep doesn't make it jump
                let dt = if animating { last_frame.elapsed().as_secs_f32().min(0.05) } else { 0.016 };
                let steps = 8;
                let s = dt / steps as f32;
                for _ in 0..steps {
                    vw += ((tw - w) * 320.0 - vw * 27.0) * s;
                    vh += ((th - h) * 320.0 - vh * 27.0) * s;
                    w += vw * s;
                    h += vh * s;
                }
                w = w.clamp(36.0, MAX_W + PAD);
                h = h.clamp(20.0, MAX_H + PAD / 2.0);
                if (w - tw).abs() + (h - th).abs() < 0.6 && vw.abs() + vh.abs() < 8.0 {
                    (w, h, vw, vh) = (tw, th, 0.0, 0.0);
                }
            } else {
                (w, h, vw, vh) = (tw, th, 0.0, 0.0);
            }
            dirty = true;
        }
        animating = (w, h) != (tw, th);

        if dirty {
            last_frame = Instant::now();
            app.ui.draw(&mut px, &view, w, h);

            // only the island itself takes mouse input; clicks around it reach the desktop
            let rect = (
                ((win_w as f32 - tw.max(w)) / 2.0) as i16,
                PAD as i16,
                tw.max(w) as u16,
                th.max(h) as u16,
            );
            if rect != input_rect {
                input_rect = rect;
                let r = Rectangle { x: rect.0, y: rect.1, width: rect.2, height: rect.3 };
                conn.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, win, 0, 0, &[r])?;
            }

            let mut bgra = px.data().to_vec();
            for p in bgra.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
            conn.put_image(ImageFormat::Z_PIXMAP, win, gc, win_w, win_h, 0, 0, 0, 32, &bgra)?;
            conn.flush()?;
        }
        app.dirty = false;
    }
}
