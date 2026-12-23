//! Everything that is drawn, plus where the clickable areas are.
use crate::{agents::Agent, voice::{Session, Stage}, config::Config, data::{Media, Stats}};
use chrono::{DateTime, Datelike, Local, NaiveDate};
use fontdue::{Font, FontSettings};
use std::sync::OnceLock;
mod screens;
pub use screens::{pages_of, Alert, Ask, Detail, DetailKind};
use tiny_skia::*;

pub struct Theme {
    name: &'static str,
    bg: u32,
    text: u32,
    dim: u32,
    border: u32,
}

const fn theme(name: &'static str, bg: u32, text: u32, dim: u32, border: u32) -> Theme {
    Theme { name, bg, text, dim, border }
}

pub const THEMES: [Theme; 8] = [
    theme("Obsidian", 0x08080A, 0xFFFFFF, 0x9B9BA5, 0x1E1E22),
    theme("Graphite", 0x1C1C1E, 0xFFFFFF, 0xA8A8AE, 0x323236),
    theme("Slate", 0x111721, 0xE9EEF6, 0x92A2B8, 0x232C3A),
    theme("Nord", 0x2E3440, 0xECEFF4, 0xA7B0C0, 0x3B4252),
    theme("Evergreen", 0x0C1512, 0xE4F1EA, 0x8CAE9D, 0x1A2A23),
    theme("Espresso", 0x1A1512, 0xF6EEE7, 0xB7A395, 0x2E2420),
    theme("Plum", 0x16111C, 0xF1EAF6, 0xAC9BB9, 0x281F33),
    theme("Porcelain", 0xF5F6F8, 0x14161A, 0x5B6270, 0xD8DBE1),
];

const ACCENT: u32 = 0x4CC9F0;
pub const PAD: f32 = 22.0; // room around the island for the shadow
pub const MAX_W: f32 = 380.0;
pub const MAX_H: f32 = 306.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Media,
    Calendar,
    System,
    Agents,
    Chat,
    Research,
    Plan,
    Usage,
    Clipboard,
    Timer,
    Settings,
}
pub const TABS: [Tab; 11] = [Tab::Media, Tab::Agents, Tab::Chat, Tab::Research, Tab::Plan, Tab::Usage, Tab::Clipboard, Tab::Timer, Tab::Calendar, Tab::System, Tab::Settings];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit {
    Tab(usize),
    Previous,
    PlayPause,
    Next,
    Seek,
    Toggle(usize),
    Agent(usize),
    Folder(usize),
    Page,
    Mic(usize),
    VoiceCancel,
    VoiceRetry,
    VoiceConfirm,
    NewAgent,
    Row(usize),
    Back,
    Allow,
    Deny,
    ScrollDown,
    Focus,
    Reply,
    ClipClear,
    Preset(u64),
    TimerToggle,
    TimerReset,
    AskMic,
    AskClear,
    AskScroll,
}

pub struct View<'a> {
    pub cfg: &'a Config,
    pub media: Option<&'a Media>,
    pub stats: &'a Stats,
    pub agents: &'a [Agent],
    pub voice: Option<&'a Session>,
    pub detail: Option<&'a Detail>,
    pub alert: Option<&'a Alert>,
    pub repos: Option<&'a [crate::agents::Repo]>,
    /// (pane, title) the user can send a voice request to
    pub choices: &'a [(String, String)],
    pub clips: &'a [String],
    pub timer: &'a crate::timer::Timer,
    pub usage: &'a [crate::agents::Limit],
    /// the Chat / Research / Plan state when one of those tabs is showing
    pub ask: Option<&'a Ask>,
    pub page: usize,
    pub hover: Option<Hit>,
    pub battery: Option<(u8, bool)>,
    pub volume: Option<(f32, bool)>,
    pub expanded: bool,
    pub tab: usize,
    pub now: DateTime<Local>,
    pub t: f32,
}

pub fn clock_text(v: &View) -> String {
    v.now.format(if v.cfg.show_seconds { "%H:%M:%S" } else { "%H:%M" }).to_string()
}

pub fn target_size(v: &View) -> (f32, f32) {
    if v.expanded {
        let h = match TABS[v.tab] {
            Tab::Agents | Tab::Clipboard | Tab::Chat | Tab::Research | Tab::Plan => MAX_H,
            Tab::Settings => 272.0,
            Tab::Calendar => 236.0,
            _ => 210.0,
        };
        (MAX_W, h)
    } else if v.alert.is_some() {
        (340.0, 56.0)
    } else if v.volume.is_some() {
        (240.0, 36.0)
    } else if v.timer.running() {
        (120.0, 36.0)
    } else if v.media.is_some_and(|m| m.playing) {
        (210.0, 36.0)
    } else {
        let w = if v.battery.is_some() { 160.0 } else { 90.0 };
        (w + if v.cfg.show_seconds { 26.0 } else { 0.0 }, 36.0)
    }
}

pub const SEEK_X: f32 = 48.0;
pub const SEEK_W: f32 = MAX_W - 2.0 * SEEK_X;

/// Hit testing in island-local coordinates, for the fully expanded island.
pub fn hit(v: &View, x: f32, y: f32) -> Option<Hit> {
    let (w, h) = target_size(v);
    if !v.expanded || x < 0.0 || y < 0.0 || x > w || y > h {
        return None;
    }
    if !(y > h - 26.0 && !screens::modal(v)) {
        if let Some(handled) = screens::hit(v, x, y) {
            return handled;
        }
    }
    if let (true, Some(s)) = (screens::hosts_voice(TABS[v.tab]), v.voice) {
        return voice_buttons(&s.stage).into_iter().find(|b| (b.0..b.0 + b.1).contains(&x) && (BTN_Y..BTN_Y + BTN_H).contains(&y)).map(|b| b.3);
    }
    if y > h - 26.0 {
        let i = ((x - (w / 2.0 - TABS.len() as f32 * 14.0)) / 28.0).floor();
        return (i >= 0.0 && (i as usize) < TABS.len()).then_some(Hit::Tab(i as usize));
    }
    match TABS[v.tab] {
        Tab::Media if v.media.is_some() => {
            if (y - 114.0).abs() < 14.0 && (SEEK_X..SEEK_X + SEEK_W).contains(&x) {
                return Some(Hit::Seek);
            }
            if (y - 150.0).abs() < 28.0 {
                for (cx, h) in [(-64.0, Hit::Previous), (0.0, Hit::PlayPause), (64.0, Hit::Next)] {
                    if (x - w / 2.0 - cx).abs() < 30.0 {
                        return Some(h);
                    }
                }
            }
            None
        }
        Tab::Agents => {
            if y < CARD_TOP {
                return (pages(v.agents.len()) > 1 && (w - 160.0..w - 92.0).contains(&x)).then_some(Hit::Page);
            }
            let slot = ((y - CARD_TOP) / CARD_STEP).floor() as usize;
            let cy = y - CARD_TOP - slot as f32 * CARD_STEP;
            let i = v.page * PER_PAGE + slot;
            if slot >= PER_PAGE || cy > CARD_H || i >= v.agents.len() || !(16.0..w - 16.0).contains(&x) {
                return None;
            }
            let a = &v.agents[i];
            let on_buttons = x > w - 58.0;
            if on_buttons && cy < CARD_H / 2.0 && a.pane.is_some() {
                Some(Hit::Mic(i))
            } else if on_buttons && cy >= CARD_H / 2.0 && a.path.is_some() {
                Some(Hit::Folder(i))
            } else {
                a.pane.is_some().then_some(Hit::Agent(i))
            }
        }
        Tab::Settings => {
            let row = ((y - 14.0) / 33.0).floor();
            let col = (x >= w / 2.0) as usize;
            (row >= 0.0 && row < 7.0 && row as usize * 2 + col < 13).then_some(Hit::Toggle(row as usize * 2 + col))
        }
        _ => None,
    }
}

pub fn toggle(cfg: &mut Config, i: usize) {
    match i {
        0 => cfg.animations ^= true,
        1 => cfg.shadow ^= true,
        2 => cfg.transparency ^= true,
        3 => cfg.equalizer ^= true,
        4 => cfg.album_art ^= true,
        5 => cfg.volume_popup ^= true,
        6 => cfg.expand_on_hover ^= true,
        7 => cfg.show_seconds ^= true,
        8 => cfg.fps = if cfg.fps > 30 { 30 } else { 60 },
        9 => cfg.theme = (cfg.theme + 1) % THEMES.len(),
        10 => cfg.agent_alerts ^= true,
        11 => cfg.clipboard ^= true,
        12 => cfg.wake_word ^= true,
        _ => {}
    }
}

pub struct Ui {
    font: Font,
}

fn color(rgb: u32, a: f32) -> Color {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color::from_rgba8(r, g, b, (a * 255.0) as u8)
}

fn paint(rgb: u32, a: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(color(rgb, a));
    p.anti_alias = true;
    p
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = r * 0.4477; // cubic approximation of a quarter circle
    let (x2, y2) = (x + w, y + h);
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(x2 - r, y);
    p.cubic_to(x2 - k, y, x2, y + k, x2, y + r);
    p.line_to(x2, y2 - r);
    p.cubic_to(x2, y2 - k, x2 - k, y2, x2 - r, y2);
    p.line_to(x + r, y2);
    p.cubic_to(x + k, y2, x, y2 - k, x, y2 - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + k, x + k, y, x + r, y);
    p.close();
    p.finish()
}

struct Canvas<'a> {
    px: &'a mut Pixmap,
    font: &'a Font,
    ox: f32,
    oy: f32,
    alpha: f32,
    clip_w: f32,
    clip_h: f32,
}

impl Canvas<'_> {
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, rgb: u32) {
        if let Some(p) = rounded(x + self.ox, y + self.oy, w, h, r) {
            self.px.fill_path(&p, &paint(rgb, self.alpha), FillRule::Winding, Transform::identity(), None);
        }
    }

    fn poly(&mut self, pts: &[(f32, f32)], rgb: u32) {
        let mut b = PathBuilder::new();
        b.move_to(pts[0].0 + self.ox, pts[0].1 + self.oy);
        for p in &pts[1..] {
            b.line_to(p.0 + self.ox, p.1 + self.oy);
        }
        b.close();
        if let Some(p) = b.finish() {
            self.px.fill_path(&p, &paint(rgb, self.alpha), FillRule::Winding, Transform::identity(), None);
        }
    }

    fn image(&mut self, img: &Pixmap, x: f32, y: f32, size: f32, radius: f32) {
        let s = size / img.width() as f32;
        let (x, y) = (x + self.ox, y + self.oy);
        let paint = Paint {
            shader: Pattern::new(img.as_ref(), SpreadMode::Pad, FilterQuality::Bilinear, self.alpha, Transform::from_row(s, 0.0, 0.0, s, x, y)),
            anti_alias: true,
            ..Default::default()
        };
        if let Some(p) = rounded(x, y, size, size, radius) {
            self.px.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    fn width(&self, s: &str, size: f32) -> f32 {
        s.chars().map(|c| self.font.metrics(c, size).advance_width).sum()
    }

    /// Draws `s` with its baseline at `y`, clipped to the island.
    fn text(&mut self, s: &str, x: f32, y: f32, size: f32, rgb: u32) {
        let [_, r, g, b] = rgb.to_be_bytes();
        let (pw, ph) = (self.px.width() as i32, self.px.height() as i32);
        let (max_x, max_y) = ((self.ox + self.clip_w) as i32, (self.oy + self.clip_h) as i32);
        let mut pen = x + self.ox;
        let pixels = self.px.pixels_mut();
        for ch in s.chars() {
            let (m, cov) = self.font.rasterize(ch, size);
            let gx = pen.round() as i32 + m.xmin;
            let gy = (y + self.oy).round() as i32 - m.ymin - m.height as i32;
            for row in 0..m.height as i32 {
                for col in 0..m.width as i32 {
                    let (dx, dy) = (gx + col, gy + row);
                    if dx < 0 || dy < 0 || dx >= pw.min(max_x) || dy >= ph.min(max_y) {
                        continue;
                    }
                    let a = cov[row as usize * m.width + col as usize] as f32 / 255.0 * self.alpha;
                    let d = &mut pixels[(dy * pw + dx) as usize];
                    let mix = |s: u8, d: u8| (s as f32 * a + d as f32 * (1.0 - a)) as u8;
                    let na = mix(255, d.alpha());
                    let ch = |s: u8, d: u8| mix(s, d).min(na);
                    *d = PremultipliedColorU8::from_rgba(ch(r, d.red()), ch(g, d.green()), ch(b, d.blue()), na).unwrap();
                }
            }
            pen += m.advance_width;
        }
    }

    fn text_fit(&mut self, s: &str, x: f32, y: f32, size: f32, rgb: u32, max: f32) {
        if self.width(s, size) <= max {
            return self.text(s, x, y, size, rgb);
        }
        let mut t: String = s.to_owned();
        while !t.is_empty() && self.width(&t, size) + self.width("…", size) > max {
            t.pop();
        }
        t.push('…');
        self.text(&t, x, y, size, rgb);
    }

    fn text_center(&mut self, s: &str, cx: f32, y: f32, size: f32, rgb: u32) {
        let w = self.width(s, size);
        self.text(s, cx - w / 2.0, y, size, rgb);
    }
}

impl Ui {
    pub fn new() -> Result<Self, String> {
        let out = std::process::Command::new("fc-match").args(["-f", "%{file}", "Ubuntu:medium"]).output();
        let found = out.ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        for path in [found.as_str(), "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"] {
            if let Ok(bytes) = std::fs::read(path) {
                if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                    return Ok(Self { font });
                }
            }
        }
        Err("no usable .ttf font found (install fonts-ubuntu or fonts-dejavu)".into())
    }

    /// Draws the island at its current animated size, centered at the top of `px`.
    pub fn draw(&self, px: &mut Pixmap, v: &View, w: f32, h: f32) {
        px.fill(Color::TRANSPARENT);
        let th = &THEMES[v.cfg.theme];
        let ox = (px.width() as f32 - w) / 2.0;
        let oy = PAD;
        let r = (h / 2.0).min(28.0);

        if v.cfg.shadow {
            for i in 1..=8 {
                let s = i as f32 * 2.0;
                if let Some(p) = rounded(ox - s, oy - s + 4.0, w + 2.0 * s, h + 2.0 * s, r + s) {
                    px.fill_path(&p, &paint(0, 0.035), FillRule::Winding, Transform::identity(), None);
                }
            }
        }
        if let Some(p) = rounded(ox, oy, w, h, r) {
            // Source: replace the shadow underneath, so transparency shows the desktop
            let mut bg = paint(th.bg, if v.cfg.transparency { 0.90 } else { 1.0 });
            bg.blend_mode = BlendMode::Source;
            px.fill_path(&p, &bg, FillRule::Winding, Transform::identity(), None);
            px.stroke_path(&p, &paint(th.border, 1.0), &Stroke::default(), Transform::identity(), None);
        }

        let mut c = Canvas { px, font: &self.font, ox, oy, alpha: 1.0, clip_w: w, clip_h: h };
        if v.expanded {
            // content fades in as the island grows
            c.alpha = ((h - 60.0) / 100.0).clamp(0.0, 1.0);
            if c.alpha == 0.0 {
                return;
            }
            c.ox = (c.px.width() as f32 - MAX_W) / 2.0;
            let (tw, th_h) = target_size(v);
            if !screens::draw(&mut c, v, th) { match TABS[v.tab] {
                Tab::Media => media(&mut c, v, th),
                Tab::Calendar => calendar(&mut c, v, th),
                Tab::System => system(&mut c, v, th),
                Tab::Agents => match v.voice {
                    Some(s) => voice_panel(&mut c, s, th),
                    None => agents(&mut c, v, th),
                },
                Tab::Chat | Tab::Research | Tab::Plan => {
                    if let Some(s) = v.voice {
                        voice_panel(&mut c, s, th);
                    }
                }
                Tab::Settings => settings(&mut c, v, th),
                Tab::Usage | Tab::Clipboard | Tab::Timer => {}
            } }
            let talking = screens::modal(v);
            for i in 0..if talking { 0 } else { TABS.len() } {
                let on = i == v.tab;
                let cx = tw / 2.0 - (TABS.len() - 1) as f32 * 14.0 + i as f32 * 28.0;
                let dw = if on { 16.0 } else { 6.0 };
                c.rect(cx - dw / 2.0, th_h - 16.0, dw, 6.0, 3.0, if on { th.text } else { th.dim });
            }
            // hovering a dot says what the tab holds
            if let (false, Some(Hit::Tab(i))) = (talking, v.hover) {
                let tip = tab_tip(TABS[i]);
                let cx = tw / 2.0 - (TABS.len() - 1) as f32 * 14.0 + i as f32 * 28.0;
                let w = c.width(tip, 11.5) + 22.0;
                let (x, y) = ((cx - w / 2.0).clamp(8.0, tw - w - 8.0), th_h - 48.0);
                c.rect(x, y, w, 24.0, 12.0, th.border);
                c.rect(x + 1.0, y + 1.0, w - 2.0, 22.0, 11.0, th.bg);
                c.text_center(tip, x + w / 2.0, y + 16.0, 11.5, th.text);
            }
        } else if let Some(a) = v.alert {
            screens::alert(&mut c, a, th);
        } else if let Some((vol, muted)) = v.volume {
            speaker(&mut c, th, muted);
            c.rect(46.0, 15.0, 136.0, 6.0, 3.0, th.border);
            c.rect(46.0, 15.0, (136.0 * vol.min(1.0)).max(6.0), 6.0, 3.0, if muted { th.dim } else { ACCENT });
            c.text_center(&format!("{:.0}", vol * 100.0), 208.0, 23.0, 13.0, th.text);
        } else if v.timer.running() {
            screens::timer_pill(&mut c, v.timer, th);
        } else if let Some(m) = v.media.filter(|m| m.playing) {
            cover(&mut c, v, m, th, 6.0, 6.0, 24.0);
            c.text_fit(&m.title, 39.0, 23.0, 13.0, th.text, 128.0);
            for i in 0..4 {
                let bh = if v.cfg.equalizer {
                    5.0 + 13.0 * (v.t * (5.0 + i as f32 * 1.3) + i as f32 * 1.7).sin().abs()
                } else {
                    [9.0, 16.0, 12.0, 7.0][i]
                };
                c.rect(175.0 + i as f32 * 5.0, 18.0 - bh / 2.0, 3.0, bh, 1.5, ACCENT);
            }
        } else {
            let clock = clock_text(v);
            if let Some((pct, charging)) = v.battery {
                let cw = if v.cfg.show_seconds { 26.0 } else { 0.0 };
                c.text(&clock, 16.0, 23.0, 14.0, th.text);
                c.rect(64.0 + cw, 10.0, 1.0, 16.0, 0.5, th.border);
                let bx = 75.0 + cw;
                c.rect(bx, 12.5, 23.0, 11.0, 3.0, th.dim);
                c.rect(bx + 23.5, 16.0, 2.0, 4.0, 1.0, th.dim);
                c.rect(bx + 1.0, 13.5, 21.0, 9.0, 2.0, th.bg);
                let fill = if charging { 0x34C759 } else if pct <= 20 { 0xFF453A } else { th.text };
                c.rect(bx + 2.0, 14.5, (19.0 * pct as f32 / 100.0).max(2.0), 7.0, 1.5, fill);
                c.text(&format!("{pct}%"), bx + 32.0, 23.0, 13.0, th.dim);
            } else {
                c.text_center(&clock, w / 2.0, 23.0, 14.0, th.text);
            }
        }
    }
}

fn tab_tip(t: Tab) -> &'static str {
    match t {
        Tab::Media => "Music  ·  now playing and controls",
        Tab::Agents => "Agents  ·  your running AI agents",
        Tab::Chat => "Chat  ·  talk with Claude by voice",
        Tab::Research => "Research  ·  look things up on the web",
        Tab::Plan => "Plan  ·  turn a goal into steps",
        Tab::Usage => "Usage  ·  Claude and Codex limits",
        Tab::Clipboard => "Clipboard  ·  your last copied texts",
        Tab::Timer => "Timer  ·  focus countdown",
        Tab::Calendar => "Calendar  ·  this month",
        Tab::System => "System  ·  CPU, RAM, disk, network",
        Tab::Settings => "Settings  ·  themes and effects",
    }
}

fn speaker(c: &mut Canvas, th: &Theme, muted: bool) {
    c.poly(&[(17.0, 15.0), (21.0, 15.0), (27.0, 10.0), (27.0, 26.0), (21.0, 21.0), (17.0, 21.0)], th.text);
    if muted {
        c.poly(&[(14.0, 9.0), (16.0, 8.0), (33.0, 26.0), (31.0, 28.0)], 0xFF453A);
    } else {
        c.rect(30.0, 14.0, 2.0, 8.0, 1.0, th.text);
    }
}

fn cover(c: &mut Canvas, v: &View, m: &Media, th: &Theme, x: f32, y: f32, size: f32) {
    let radius = size * 0.22;
    match m.art.as_ref().filter(|_| v.cfg.album_art) {
        Some(art) => c.image(art, x, y, size, radius),
        None => {
            c.rect(x, y, size, size, radius, th.border);
            let (cx, cy, k) = (x + size / 2.0, y + size / 2.0, size / 64.0);
            c.poly(&[(cx - 10.0 * k, cy - 15.0 * k), (cx + 16.0 * k, cy), (cx - 10.0 * k, cy + 15.0 * k)], ACCENT);
        }
    }
}

fn mmss(us: i64) -> String {
    let s = us / 1_000_000;
    format!("{}:{:02}", s / 60, s % 60)
}

fn media(c: &mut Canvas, v: &View, th: &Theme) {
    let Some(m) = v.media else {
        c.text_center("Nothing playing", MAX_W / 2.0, 90.0, 17.0, th.text);
        c.text_center("Start music or a video in any player", MAX_W / 2.0, 116.0, 13.0, th.dim);
        return;
    };
    cover(c, v, m, th, 24.0, 20.0, 64.0);
    c.text_fit(&m.title, 104.0, 48.0, 17.0, th.text, 252.0);
    c.text_fit(&m.artist, 104.0, 71.0, 13.0, th.dim, 252.0);
    let pos = m.position();
    let f = if m.len_us > 0 { pos as f32 / m.len_us as f32 } else { 0.0 };
    c.rect(SEEK_X, 112.0, SEEK_W, 4.0, 2.0, th.border);
    c.rect(SEEK_X, 112.0, (SEEK_W * f).max(4.0), 4.0, 2.0, ACCENT);
    c.text_center(&mmss(pos), 26.0, 118.0, 11.0, th.dim);
    c.text_center(&mmss(m.len_us), MAX_W - 26.0, 118.0, 11.0, th.dim);

    let (cx, cy) = (MAX_W / 2.0, 150.0);
    c.rect(cx - 22.0, cy - 22.0, 44.0, 44.0, 22.0, th.text);
    if m.playing {
        c.rect(cx - 7.0, cy - 9.0, 5.0, 18.0, 1.5, th.bg);
        c.rect(cx + 2.0, cy - 9.0, 5.0, 18.0, 1.5, th.bg);
    } else {
        c.poly(&[(cx - 6.0, cy - 10.0), (cx + 11.0, cy), (cx - 6.0, cy + 10.0)], th.bg);
    }
    for dir in [-1.0f32, 1.0] {
        let x = cx + dir * 64.0;
        c.poly(&[(x - dir * 10.0, cy - 9.0), (x + dir * 6.0, cy), (x - dir * 10.0, cy + 9.0)], th.text);
        c.rect(x + dir * 7.0 - 1.5, cy - 9.0, 3.0, 18.0, 1.0, th.text);
    }
}

/// (empty cells before day 1, days in month), weeks starting on Sunday
fn month_grid(year: i32, month: u32) -> (u32, u32) {
    let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap();
    let next = NaiveDate::from_ymd_opt(year + (month == 12) as i32, month % 12 + 1, 1).unwrap();
    (first.weekday().num_days_from_sunday(), (next - first).num_days() as u32)
}

fn calendar(c: &mut Canvas, v: &View, th: &Theme) {
    c.text(&v.now.format("%B %Y").to_string(), 28.0, 34.0, 16.0, th.text);
    let clock = clock_text(v);
    let cw = c.width(&clock, 16.0);
    c.text(&clock, MAX_W - 28.0 - cw, 34.0, 16.0, th.dim);
    let cell = (MAX_W - 40.0) / 7.0;
    for (i, d) in ["S", "M", "T", "W", "T", "F", "S"].iter().enumerate() {
        c.text_center(d, 20.0 + cell * (i as f32 + 0.5), 62.0, 11.0, th.dim);
    }
    let (skip, days) = month_grid(v.now.year(), v.now.month());
    for day in 1..=days {
        let n = skip + day - 1;
        let (x, y) = (20.0 + cell * ((n % 7) as f32 + 0.5), 89.0 + (n / 7) as f32 * 24.0);
        let today = day == v.now.day();
        if today {
            c.rect(x - 12.0, y - 16.5, 24.0, 23.0, 11.5, 0xFF453A);
        }
        c.text_center(&day.to_string(), x, y, 13.0, if today { 0xFFFFFF } else { th.text });
    }
}

fn system(c: &mut Canvas, v: &View, th: &Theme) {
    let s = v.stats;
    for (i, (label, val)) in [("CPU", s.cpu), ("RAM", s.ram), ("Disk", s.disk)].into_iter().enumerate() {
        let y = 42.0 + i as f32 * 38.0;
        let bar = if val > 0.9 { 0xFF453A } else if val > 0.75 { 0xFF9F0A } else { ACCENT };
        c.text(label, 28.0, y + 4.0, 13.0, th.dim);
        c.rect(82.0, y - 4.0, 218.0, 8.0, 4.0, th.border);
        c.rect(82.0, y - 4.0, (218.0 * val).max(8.0), 8.0, 4.0, bar);
        c.text(&format!("{:.0}%", val * 100.0), 312.0, y + 4.0, 13.0, th.text);
    }
    let speed = |k: f32| if k >= 1024.0 { format!("{:.1} MB/s", k / 1024.0) } else { format!("{k:.0} KB/s") };
    c.text(&format!("Down  {}", speed(s.down_kbs)), 28.0, 166.0, 13.0, th.dim);
    c.text(&format!("Up  {}", speed(s.up_kbs)), 210.0, 166.0, 13.0, th.dim);
}

const CARD_TOP: f32 = 42.0;
const CARD_H: f32 = 72.0;
const CARD_STEP: f32 = CARD_H + 8.0;
const PER_PAGE: usize = 3;

pub fn pages(agents: usize) -> usize {
    agents.div_ceil(PER_PAGE).max(1)
}

fn logo(kind: &str) -> Option<&'static Pixmap> {
    static LOGOS: OnceLock<Vec<(&str, Pixmap)>> = OnceLock::new();
    let all = LOGOS.get_or_init(|| {
        macro_rules! load {
            ($($n:literal),*) => { vec![$(($n, {
                let img = image::load_from_memory(include_bytes!(concat!("../assets/agents/", $n, ".png"))).unwrap().to_rgba8();
                let mut px = Pixmap::new(img.width(), img.height()).unwrap();
                for (d, s) in px.pixels_mut().iter_mut().zip(img.pixels()) {
                    *d = ColorU8::from_rgba(s[0], s[1], s[2], s[3]).premultiply();
                }
                px
            })),*] };
        }
        load!("claude", "codex", "gemini", "opencode", "copilot", "cursor")
    });
    let kind = if kind == "cursor-agent" { "cursor" } else { kind };
    all.iter().find(|(n, _)| *n == kind).map(|(_, p)| p)
}

fn ago(ms: i64) -> String {
    match ms.max(0) / 1000 {
        s @ 0..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m", s / 60),
        s @ 3600..86400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86400),
    }
}

fn state_color(state: &str) -> u32 {
    match state {
        "working" | "running" => ACCENT,
        "done" => 0x34C759,
        _ => 0xFF9F0A,
    }
}

fn agents(c: &mut Canvas, v: &View, th: &Theme) {
    let base = c.alpha;
    c.text("Agents", 22.0, 29.0, 16.0, th.text);
    let n = pages(v.agents.len());
    if n > 1 {
        if v.hover == Some(Hit::Page) {
            c.rect(MAX_W - 156.0, 11.0, 60.0, 25.0, 12.5, th.border);
        }
        c.text_center(&format!("{} / {n}  ›", v.page + 1), MAX_W - 126.0, 28.0, 12.0, th.dim);
    }
    c.alpha = base * if v.hover == Some(Hit::NewAgent) { 0.30 } else { 0.18 };
    c.rect(MAX_W - 88.0, 9.0, 72.0, 27.0, 13.5, ACCENT);
    c.alpha = base;
    c.text_center("+ New", MAX_W - 52.0, 27.5, 12.5, th.text);
    // state counters next to the title
    let mut x = 88.0;
    for color in [0xFF9F0A, ACCENT, 0x34C759] {
        let count = v.agents.iter().filter(|a| state_color(&a.state) == color).count();
        if count > 0 {
            c.rect(x, 19.0, 8.0, 8.0, 4.0, color);
            let s = count.to_string();
            c.text(&s, x + 13.0, 28.0, 12.0, th.dim);
            x += 27.0 + c.width(&s, 12.0);
        }
    }
    if v.agents.is_empty() {
        c.text_center("No agents running", MAX_W / 2.0, 150.0, 17.0, th.text);
        c.text_center("Claude, Codex and other agents show up here", MAX_W / 2.0, 176.0, 13.0, th.dim);
    }
    for (slot, (i, a)) in v.agents.iter().enumerate().skip(v.page * PER_PAGE).take(PER_PAGE).enumerate() {
        let y = CARD_TOP + slot as f32 * CARD_STEP;
        let hot = matches!(v.hover, Some(Hit::Agent(h) | Hit::Folder(h) | Hit::Mic(h)) if h == i);
        // cards are a tint of the text color, so they work on dark and light themes
        c.alpha = base * if hot { 0.13 } else { 0.07 };
        c.rect(16.0, y, MAX_W - 32.0, CARD_H, 16.0, th.text);
        c.alpha = base;

        // fixed dark tile: several logos are white
        c.rect(26.0, y + 14.0, 44.0, 44.0, 12.0, 0x26262B);
        match logo(&a.kind) {
            Some(img) => c.image(img, 33.0, y + 21.0, 30.0, 0.0),
            None => {
                let initial: String = a.kind.chars().take(1).flat_map(char::to_uppercase).collect();
                c.text_center(&initial, 48.0, y + 44.0, 22.0, 0xFFFFFF);
            }
        }

        let tw = if a.path.is_some() || a.pane.is_some() { 230.0 } else { 264.0 };
        c.text_fit(&a.title, 82.0, y + 24.0, 13.5, th.text, tw);
        let sub = if a.activity.is_empty() { a.project.clone() } else { format!("{} · {}", a.project, a.activity) };
        c.text_fit(&sub, 82.0, y + 41.0, 11.0, th.dim, tw);

        let color = state_color(&a.state);
        let label = match a.since_ms {
            Some(t) => format!("{} · {}", a.state, ago(v.now.timestamp_millis() - t)),
            None => a.state.clone(),
        };
        let bw = c.width(&label, 10.0) + 26.0;
        c.alpha = base * 0.18;
        c.rect(82.0, y + 48.0, bw, 17.0, 8.5, color);
        c.alpha = base;
        c.rect(90.0, y + 53.5, 6.0, 6.0, 3.0, color);
        c.text(&label, 101.0, y + 60.0, 10.0, th.text);

        if a.pane.is_some() {
            let (mx, my) = (MAX_W - 54.0, y + 5.0);
            let on = v.hover == Some(Hit::Mic(i));
            if on {
                c.rect(mx - 3.0, my, 32.0, 30.0, 10.0, th.border);
            }
            mic(c, mx + 13.0, my + 5.0, 1.0, if on { ACCENT } else { th.dim });
        }
        if a.path.is_some() {
            let (fx, fy) = (MAX_W - 54.0, y + 36.0);
            if v.hover == Some(Hit::Folder(i)) {
                c.rect(fx - 3.0, fy + 2.0, 32.0, 30.0, 10.0, th.border);
            }
            let ink = if v.hover == Some(Hit::Folder(i)) { ACCENT } else { th.dim };
            c.rect(fx + 4.0, fy + 9.0, 9.0, 6.0, 2.0, ink);
            c.rect(fx + 4.0, fy + 11.5, 18.0, 12.5, 2.5, ink);
        }
    }
}

const BTN_Y: f32 = 252.0;
const BTN_H: f32 = 38.0;

/// (x, width, label, action)
fn voice_buttons(stage: &Stage) -> Vec<(f32, f32, &'static str, Hit)> {
    match stage {
        Stage::Recording { .. } => vec![(20.0, 164.0, "Cancel", Hit::VoiceCancel), (196.0, 164.0, "Done", Hit::VoiceConfirm)],
        Stage::Review(_) => vec![
            (20.0, 105.0, "Cancel", Hit::VoiceCancel),
            (137.0, 105.0, "Again", Hit::VoiceRetry),
            (254.0, 106.0, "Send", Hit::VoiceConfirm),
        ],
        Stage::Transcribing => vec![(108.0, 164.0, "Cancel", Hit::VoiceCancel)],
        Stage::Sending | Stage::Pick(_) => vec![],
        Stage::Note(_) => vec![(108.0, 164.0, "OK", Hit::VoiceConfirm)],
    }
}

fn mic(c: &mut Canvas, cx: f32, y: f32, k: f32, rgb: u32) {
    c.rect(cx - 3.5 * k, y, 7.0 * k, 12.0 * k, 3.5 * k, rgb);
    c.rect(cx - 7.0 * k, y + 14.0 * k, 14.0 * k, 2.0 * k, k, rgb);
    c.rect(cx - 7.0 * k, y + 8.0 * k, 2.0 * k, 7.0 * k, k, rgb);
    c.rect(cx + 5.0 * k, y + 8.0 * k, 2.0 * k, 7.0 * k, k, rgb);
    c.rect(cx - k, y + 15.0 * k, 2.0 * k, 5.0 * k, k, rgb);
}

fn wrap(c: &Canvas, text: &str, size: f32, max: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(l) if c.width(&format!("{l} {word}"), size) <= max => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_owned()),
        }
    }
    lines
}

fn voice_panel(c: &mut Canvas, s: &Session, th: &Theme) {
    let mid = MAX_W / 2.0;
    let to = s.title();
    c.text_fit(&to, 22.0, 32.0, 13.0, th.dim, MAX_W - 44.0);
    match &s.stage {
        Stage::Recording { since, .. } => {
            c.rect(mid - 48.0, 66.0, 96.0, 96.0, 48.0, 0xFF453A);
            mic(c, mid, 88.0, 2.6, 0xFFFFFF);
            let secs = since.elapsed().as_secs();
            c.text_center(&format!("Listening...  {}:{:02}", secs / 60, secs % 60), mid, 200.0, 16.0, th.text);
            c.text_center("Speak your request, then press Done", mid, 224.0, 12.0, th.dim);
        }
        Stage::Transcribing => {
            c.text_center("Transcribing...", mid, 140.0, 18.0, th.text);
            c.text_center("This runs on your computer and takes a few seconds", mid, 168.0, 12.0, th.dim);
        }
        Stage::Sending => c.text_center("Sending...", mid, 150.0, 18.0, th.text),
        Stage::Pick(_) => {}
        Stage::Review(text) => {
            let lines = wrap(c, text, 14.0, MAX_W - 48.0);
            for (i, line) in lines.iter().take(9).enumerate() {
                let cut = i == 8 && lines.len() > 9;
                let shown = if cut { format!("{line}…") } else { line.clone() };
                c.text_fit(&shown, 24.0, 68.0 + i as f32 * 20.0, 14.0, th.text, MAX_W - 48.0);
            }
        }
        Stage::Note(msg) => {
            for (i, line) in wrap(c, msg, 15.0, MAX_W - 60.0).iter().take(6).enumerate() {
                c.text_center(line, mid, 120.0 + i as f32 * 22.0, 15.0, th.text);
            }
        }
    }
    let base = c.alpha;
    for (x, w, label, hit) in voice_buttons(&s.stage) {
        let primary = hit == Hit::VoiceConfirm;
        c.alpha = base * if primary { 1.0 } else { 0.10 };
        c.rect(x, BTN_Y, w, BTN_H, 19.0, if primary { ACCENT } else { th.text });
        c.alpha = base;
        c.text_center(label, x + w / 2.0, BTN_Y + 24.5, 14.0, if primary { 0x04222C } else { th.text });
    }
}

fn settings(c: &mut Canvas, v: &View, th: &Theme) {
    let g = v.cfg;
    let fps = g.fps.to_string();
    let items: [(&str, Option<bool>, &str); 13] = [
        ("Animations", Some(g.animations), ""),
        ("Shadow", Some(g.shadow), ""),
        ("Transparency", Some(g.transparency), ""),
        ("Equalizer", Some(g.equalizer), ""),
        ("Album art", Some(g.album_art), ""),
        ("Volume popup", Some(g.volume_popup), ""),
        ("Open on hover", Some(g.expand_on_hover), ""),
        ("Seconds", Some(g.show_seconds), ""),
        ("FPS", None, &fps),
        ("Theme", None, THEMES[g.theme].name),
        ("Agent alerts", Some(g.agent_alerts), ""),
        ("Clipboard", Some(g.clipboard), ""),
        ("Wake word", Some(g.wake_word), ""),
    ];
    for (i, (label, on, value)) in items.into_iter().enumerate() {
        let x = 20.0 + (i % 2) as f32 * 178.0;
        let y = 31.0 + (i / 2) as f32 * 33.0;
        c.text(label, x, y + 4.0, 12.0, th.text);
        match on {
            Some(on) => {
                let sx = x + 128.0;
                c.rect(sx, y - 9.0, 32.0, 18.0, 9.0, if on { ACCENT } else { th.border });
                c.rect(sx + if on { 16.0 } else { 2.0 }, y - 7.0, 14.0, 14.0, 7.0, if on { 0xFFFFFF } else { th.dim });
            }
            None => {
                let w = c.width(value, 12.0);
                c.text(value, x + 160.0 - w, y + 4.0, 12.0, ACCENT);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{agents::{Limit, Repo}, timer::Timer};
    use std::{sync::Arc, time::Instant};

    #[test]
    fn calendar_grid() {
        assert_eq!(month_grid(2026, 12), (2, 31));
        assert_eq!(month_grid(2028, 2), (2, 29));
    }

    fn tab(t: Tab) -> usize {
        TABS.iter().position(|x| *x == t).unwrap()
    }

    /// Renders every state; set SNAP_DIR to also get PNGs to look at.
    #[test]
    fn renders_every_state() {
        let ui = Ui::new().unwrap();
        let mut cfg = Config::default();
        let m = Media {
            title: "Midnight Drive".into(),
            artist: "The Night Owls".into(),
            playing: true,
            pos_us: 83_000_000,
            len_us: 215_000_000,
            at: Instant::now(),
            art: Some(Arc::new({
                let mut p = Pixmap::new(64, 64).unwrap();
                p.fill(color(0xC2410C, 1.0));
                p
            })),
        };
        let stats = Stats { cpu: 0.42, ram: 0.81, disk: 0.93, down_kbs: 1800.0, up_kbs: 64.0 };
        let agent = |kind: &str, title: &str, activity: &str, state: &str, secs: i64| Agent {
            kind: kind.into(),
            title: title.into(),
            project: "my-project".into(),
            activity: activity.into(),
            prompt: String::new(),
            state: state.into(),
            since_ms: Some(Local::now().timestamp_millis() - secs * 1000),
            path: Some("/tmp".into()),
            pane: Some("t:l".into()),
        };
        let list = [
            agent("codex", "Approve database migration", "Allow running migrate?", "waiting", 40),
            agent("claude", "Remove the RAG feature", "Editing the chat service", "working", 750),
            agent("gemini", "Landing page copy", "Updated the hero text", "done", 7300),
            agent("opencode", "Fourth agent, on page two", "", "done", 90000),
        ];
        let timer = Timer::new(25);
        let mut running = Timer::new(25);
        running.toggle(Instant::now());
        let limits = [
            Limit { provider: "claude".into(), label: "Claude, 5 hours".into(), used: 29.0, resets: "1:30 PM".into() },
            Limit { provider: "claude".into(), label: "Claude, this week".into(), used: 81.0, resets: "Mon 9:00 PM".into() },
            Limit { provider: "codex".into(), label: "Codex, 5 hours".into(), used: 94.0, resets: "Sat 9:22 AM".into() },
        ];
        let clips = ["cargo run --release".to_owned(), "https://github.com/example/project".to_owned(), "Meeting moved to 3pm on Friday".to_owned()];
        let repos = [Repo { id: "1".into(), name: "my-website".into() }, Repo { id: "2".into(), name: "api-server".into() }];
        let choices = [("a".to_owned(), "Remove the RAG feature".to_owned()), ("b".to_owned(), "Landing page copy".to_owned())];
        let alert = Alert { pane: None, kind: "claude".into(), title: "Remove the RAG feature".into(), message: "Needs you · my-project".into(), color: 0xFF9F0A };
        let detail = |kind, text: &str| {
            let mut d = Detail { id: 0, pane: String::new(), title: "Remove the RAG feature".into(), kind: DetailKind::Loading, text: String::new(), lines: vec![], scroll: 0, seen_end: false };
            d.set(&ui, kind, text.into());
            d
        };
        let perm = detail(DetailKind::Permission, "Bash command\nRun the database migration\nnpm run db:migrate -- --env staging\nDo you want to proceed?");
        let reply = detail(DetailKind::Reply, "I removed the RAG feature from the app.\n\nThe search button is hidden, the three API calls are behind a flag, and the tests pass. Nothing was deleted, so you can turn it back on later.");
        let pick = Session::demo(Stage::Pick("Run the tests again and fix what fails".into()));
        let review = Session::demo(Stage::Review("Run the tests again and fix whatever is failing in the login page. When you are done, open a pull request.".into()));

        let base = View {
            cfg: &cfg, media: None, stats: &stats, agents: &list, voice: None, detail: None, alert: None,
            repos: None, choices: &choices, clips: &clips, timer: &timer, usage: &limits, ask: None,
            page: 0, hover: None, battery: Some((76, false)), volume: None, expanded: true, tab: 0, now: Local::now(), t: 1.0,
        };
        let on = |t: Tab| View { tab: tab(t), ..base };
        let answer = Ask {
            history: vec![(true, "What is Rust?".into())],
            prompt: "What is Rust?".into(),
            lines: (0..14).map(|i| format!("answer line {i}")).collect(),
            ..Default::default()
        };
        let empty_ask = Ask::default();
        let cases = [
            ("idle", View { expanded: false, ..base }),
            ("volume", View { expanded: false, volume: Some((0.65, false)), ..base }),
            ("playing", View { expanded: false, media: Some(&m), ..base }),
            ("alert", View { expanded: false, alert: Some(&alert), ..base }),
            ("timer-pill", View { expanded: false, timer: &running, ..base }),
            ("media", View { media: Some(&m), ..base }),
            ("agents", View { hover: Some(Hit::Agent(1)), ..on(Tab::Agents) }),
            ("approve", View { detail: Some(&perm), ..on(Tab::Agents) }),
            ("reply", View { detail: Some(&reply), ..on(Tab::Agents) }),
            ("new-agent", View { repos: Some(&repos), ..on(Tab::Agents) }),
            ("pick", View { voice: Some(&pick), ..on(Tab::Agents) }),
            ("voice", View { voice: Some(&review), ..on(Tab::Agents) }),
            ("usage", on(Tab::Usage)),
            ("clipboard", on(Tab::Clipboard)),
            ("timer", on(Tab::Timer)),
            ("calendar", on(Tab::Calendar)),
            ("system", on(Tab::System)),
            ("settings", on(Tab::Settings)),
            ("tip", View { hover: Some(Hit::Tab(2)), ..on(Tab::Media) }),
            ("chat", View { ask: Some(&answer), ..on(Tab::Chat) }),
            ("research", View { ask: Some(&empty_ask), ..on(Tab::Research) }),
            ("plan-voice", View { ask: Some(&answer), voice: Some(&review), ..on(Tab::Plan) }),
        ];
        for (name, v) in &cases {
            let (w, h) = target_size(v);
            let mut px = Pixmap::new((MAX_W + 2.0 * PAD) as u32, (MAX_H + 2.0 * PAD) as u32).unwrap();
            ui.draw(&mut px, v, w, h);
            assert!(px.pixels().iter().any(|p| p.alpha() > 200), "{name} drew nothing");
            if let Ok(dir) = std::env::var("SNAP_DIR") {
                px.save_png(format!("{dir}/{name}.png")).unwrap();
            }
        }

        let v = View { media: Some(&m), ..base };
        assert_eq!(hit(&v, 190.0, 150.0), Some(Hit::PlayPause));
        assert_eq!(hit(&v, 254.0, 150.0), Some(Hit::Next));
        assert_eq!(hit(&v, 190.0, 114.0), Some(Hit::Seek));
        assert_eq!(hit(&v, 330.0, 200.0), Some(Hit::Tab(10)));
        let v = on(Tab::Settings);
        assert_eq!(hit(&v, 40.0, 222.0), Some(Hit::Toggle(12)));
        assert_eq!(hit(&v, 250.0, 222.0), None);
        let v = View { ask: Some(&answer), ..on(Tab::Chat) };
        assert_eq!(hit(&v, 340.0, 20.0), Some(Hit::AskMic));
        assert_eq!(hit(&v, 250.0, 20.0), Some(Hit::AskClear));
        assert_eq!(hit(&v, 100.0, 150.0), Some(Hit::AskScroll));
        let v = View { ask: Some(&empty_ask), ..on(Tab::Chat) };
        assert_eq!(hit(&v, 100.0, 150.0), None);
        let v = View { ask: Some(&answer), voice: Some(&review), ..on(Tab::Plan) };
        assert_eq!(hit(&v, 300.0, 270.0), Some(Hit::VoiceConfirm));
        let v = on(Tab::Agents);
        assert_eq!(hit(&v, 100.0, 60.0), Some(Hit::Agent(0)));
        assert_eq!(hit(&v, 345.0, 58.0), Some(Hit::Mic(0)));
        assert_eq!(hit(&v, 345.0, 95.0), Some(Hit::Folder(0)));
        assert_eq!(hit(&v, 250.0, 20.0), Some(Hit::Page));
        assert_eq!(hit(&v, 330.0, 20.0), Some(Hit::NewAgent));
        let v = View { detail: Some(&perm), ..on(Tab::Agents) };
        assert_eq!(hit(&v, 300.0, 270.0), Some(Hit::Allow));
        assert_eq!(hit(&v, 190.0, 270.0), Some(Hit::Deny));
        assert_eq!(hit(&v, 100.0, 60.0), None);
        // a command that doesn't fit cannot be allowed before it was scrolled through
        let mut long = detail(DetailKind::Permission, &format!("Bash command\n{}\nDo you want to proceed?", "echo step\n".repeat(30)));
        let v = View { detail: Some(&long), ..on(Tab::Agents) };
        assert_eq!(hit(&v, 300.0, 270.0), Some(Hit::ScrollDown));
        long.scroll_by(999);
        let v = View { detail: Some(&long), ..on(Tab::Agents) };
        assert_eq!(hit(&v, 300.0, 270.0), Some(Hit::Allow));
        let v = View { voice: Some(&pick), ..on(Tab::Agents) };
        assert_eq!(hit(&v, 100.0, 100.0), Some(Hit::Row(1)));
        assert_eq!(hit(&v, 190.0, 270.0), Some(Hit::VoiceCancel));
        let v = on(Tab::Clipboard);
        assert_eq!(hit(&v, 100.0, 60.0), Some(Hit::Row(0)));
        assert_eq!(hit(&v, 340.0, 25.0), Some(Hit::ClipClear));
        let v = on(Tab::Timer);
        assert_eq!(hit(&v, 120.0, 120.0), Some(Hit::Preset(15)));
        assert_eq!(hit(&v, 120.0, 160.0), Some(Hit::TimerToggle));
        let v = on(Tab::Settings);
        assert_eq!(hit(&v, 300.0, 31.0), Some(Hit::Toggle(1)));
        assert_eq!(hit(&v, 300.0, 196.0), Some(Hit::Toggle(11)));
        drop(cases);
        toggle(&mut cfg, 1);
        assert!(!cfg.shadow);
    }
}
