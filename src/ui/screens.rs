//! Agent detail / approval, pickers, clipboard, timer, usage and alert drawing.
use super::*;
use crate::agents::Limit;
use crate::timer::Timer;

#[derive(Clone)]
pub struct Alert {
    pub pane: Option<String>,
    pub kind: String,
    pub title: String,
    pub message: String,
    pub color: u32,
}

pub enum DetailKind {
    Loading,
    Reply,
    /// a permission prompt we fully parsed, so Allow / Deny can be offered
    Permission,
    Answering,
    Note,
}

pub struct Detail {
    pub id: u64,
    pub pane: String,
    pub title: String,
    pub kind: DetailKind,
    /// exact text behind `lines`; re-checked against the terminal before Allow is sent
    pub text: String,
    pub lines: Vec<String>,
    pub scroll: usize,
    /// the last line has been on screen at least once
    pub seen_end: bool,
}

const VISIBLE: usize = 11;
const LINE_H: f32 = 17.0;
const ROWS: usize = 5;
const ROW_TOP: f32 = 46.0;
const ROW_STEP: f32 = 40.0;

impl Detail {
    pub fn set(&mut self, ui: &Ui, kind: DetailKind, text: String) {
        self.lines = wrap_block(&ui.font, &text, 12.0, MAX_W - 48.0);
        self.kind = kind;
        self.text = text;
        self.scroll = 0;
        self.seen_end = self.lines.len() <= VISIBLE;
    }

    pub fn scroll_by(&mut self, delta: isize) {
        let max = self.lines.len().saturating_sub(VISIBLE);
        self.scroll = self.scroll.saturating_add_signed(delta).min(max);
        self.seen_end |= self.scroll == max;
    }
}

/// Wraps to `max` pixels keeping line breaks. Long words are split, never cut:
/// a command someone is about to approve must be shown in full.
fn wrap_block(font: &Font, text: &str, size: f32, max: f32) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let mut line = String::new();
        let mut width = 0.0;
        for ch in raw.chars().map(|c| if c.is_control() { ' ' } else { c }) {
            let cw = font.metrics(ch, size).advance_width;
            if width + cw > max && !line.is_empty() {
                let keep = match line.rfind(' ') {
                    Some(i) if i > line.len() / 2 => line.split_off(i + 1),
                    _ => String::new(),
                };
                out.push(std::mem::replace(&mut line, keep));
                width = line.chars().map(|c| font.metrics(c, size).advance_width).sum();
            }
            line.push(ch);
            width += cw;
        }
        out.push(line);
    }
    out
}

pub fn modal(v: &View) -> bool {
    match TABS[v.tab] {
        Tab::Agents => v.voice.is_some() || v.detail.is_some() || v.repos.is_some(),
        t => is_ask(t) && v.voice.is_some(),
    }
}

pub fn is_ask(t: Tab) -> bool {
    matches!(t, Tab::Chat | Tab::Research | Tab::Plan)
}

/// Tabs where a voice session is drawn and its buttons work.
pub fn hosts_voice(t: Tab) -> bool {
    t == Tab::Agents || is_ask(t)
}

/// One Chat / Research / Plan tab: the last question and a scrollable answer.
#[derive(Default)]
pub struct Ask {
    pub history: Vec<(bool, String)>,
    pub prompt: String,
    pub lines: Vec<String>,
    pub scroll: usize,
    pub busy: bool,
}

const ASK_VISIBLE: usize = 10;

impl Ask {
    pub fn show(&mut self, ui: &Ui, text: &str) {
        self.lines = wrap_block(&ui.font, text, 12.0, MAX_W - 48.0);
        self.scroll = 0;
    }

    /// Scrolls a page down, back to the top after the end.
    pub fn scroll_page(&mut self) {
        let max = self.lines.len().saturating_sub(ASK_VISIBLE);
        self.scroll = if self.scroll >= max { 0 } else { (self.scroll + ASK_VISIBLE - 2).min(max) };
    }
}

pub fn pages_of(items: usize) -> usize {
    items.div_ceil(ROWS).max(1)
}

type Button = (f32, f32, &'static str, Hit, bool);

fn detail_buttons(d: &Detail) -> Vec<Button> {
    match d.kind {
        DetailKind::Permission => vec![
            (20.0, 105.0, "Back", Hit::Back, false),
            (137.0, 105.0, "Deny", Hit::Deny, false),
            if d.seen_end { (254.0, 106.0, "Allow", Hit::Allow, true) } else { (254.0, 106.0, "Scroll down", Hit::ScrollDown, false) },
        ],
        DetailKind::Reply => vec![
            (20.0, 90.0, "Back", Hit::Back, false),
            (120.0, 130.0, "Open in Orca", Hit::Focus, false),
            (260.0, 100.0, "Reply", Hit::Reply, true),
        ],
        DetailKind::Note => vec![(20.0, 164.0, "Back", Hit::Back, false), (196.0, 164.0, "Open in Orca", Hit::Focus, true)],
        DetailKind::Loading => vec![(108.0, 164.0, "Back", Hit::Back, false)],
        DetailKind::Answering => vec![],
    }
}

fn list_buttons(pages: usize, back: Hit) -> Vec<Button> {
    if pages > 1 {
        vec![(20.0, 164.0, "Cancel", back, false), (196.0, 164.0, "More", Hit::Page, false)]
    } else {
        vec![(108.0, 164.0, "Cancel", back, false)]
    }
}

fn on_button(buttons: &[Button], x: f32, y: f32) -> Option<Hit> {
    buttons.iter().find(|b| (b.0..b.0 + b.1).contains(&x) && (BTN_Y..BTN_Y + BTN_H).contains(&y)).map(|b| b.3)
}

fn row_at(v: &View, len: usize, y: f32) -> Option<Hit> {
    let slot = ((y - ROW_TOP) / ROW_STEP).floor();
    let i = v.page * ROWS + slot.max(0.0) as usize;
    (slot >= 0.0 && (slot as usize) < ROWS && i < len).then_some(Hit::Row(i))
}

/// None: not one of these screens. Some(h): handled here, with h as the result.
pub fn hit(v: &View, x: f32, y: f32) -> Option<Option<Hit>> {
    match TABS[v.tab] {
        Tab::Agents => {
            if let Some(s) = v.voice {
                if let Stage::Pick(_) = s.stage {
                    return Some(on_button(&list_buttons(pages_of(v.choices.len()), Hit::VoiceCancel), x, y).or(row_at(v, v.choices.len(), y)));
                }
                return None;
            }
            if let Some(d) = v.detail {
                return Some(on_button(&detail_buttons(d), x, y));
            }
            if let Some(repos) = v.repos {
                return Some(on_button(&list_buttons(pages_of(repos.len()), Hit::Back), x, y).or(row_at(v, repos.len(), y)));
            }
            ((0.0..CARD_TOP).contains(&y) && (MAX_W - 92.0..MAX_W - 14.0).contains(&x)).then_some(Some(Hit::NewAgent))
        }
        Tab::Clipboard if y < 230.0 + ROW_STEP => {
            if y < ROW_TOP - 4.0 {
                return Some(if x > MAX_W - 80.0 && !v.clips.is_empty() {
                    Some(Hit::ClipClear)
                } else if (MAX_W - 160.0..MAX_W - 84.0).contains(&x) && pages_of(v.clips.len()) > 1 {
                    Some(Hit::Page)
                } else {
                    None
                });
            }
            Some(row_at(v, v.clips.len(), y))
        }
        t if is_ask(t) => {
            if v.voice.is_some() {
                return None; // the voice buttons are handled in ui.rs
            }
            if y < CARD_TOP {
                return Some(if (MAX_W - 92.0..MAX_W - 14.0).contains(&x) {
                    Some(Hit::AskMic)
                } else if (MAX_W - 160.0..MAX_W - 96.0).contains(&x) && v.ask.is_some_and(|a| !a.history.is_empty()) {
                    Some(Hit::AskClear)
                } else {
                    None
                });
            }
            Some(v.ask.is_some_and(|a| a.lines.len() > ASK_VISIBLE).then_some(Hit::AskScroll))
        }
        Tab::Timer => {
            if (108.0..138.0).contains(&y) {
                let i = ((x - 30.0) / 82.0).floor();
                if (0.0..4.0).contains(&i) {
                    return Some(Some(Hit::Preset(PRESETS[i as usize])));
                }
            }
            if (146.0..182.0).contains(&y) {
                if (62.0..186.0).contains(&x) {
                    return Some(Some(Hit::TimerToggle));
                }
                if (194.0..318.0).contains(&x) {
                    return Some(Some(Hit::TimerReset));
                }
            }
            None
        }
        _ => None,
    }
}

const PRESETS: [u64; 4] = [5, 15, 25, 45];

fn buttons(c: &mut Canvas, th: &Theme, list: &[Button]) {
    let base = c.alpha;
    for &(x, w, label, _, primary) in list {
        c.alpha = base * if primary { 1.0 } else { 0.10 };
        c.rect(x, BTN_Y, w, BTN_H, 19.0, if primary { ACCENT } else { th.text });
        c.alpha = base;
        c.text_center(label, x + w / 2.0, BTN_Y + 24.5, 13.0, if primary { 0x04222C } else { th.text });
    }
}

fn rows(c: &mut Canvas, v: &View, th: &Theme, labels: &[&str]) {
    let base = c.alpha;
    for (slot, (i, label)) in labels.iter().enumerate().skip(v.page * ROWS).take(ROWS).enumerate() {
        let y = ROW_TOP + slot as f32 * ROW_STEP;
        c.alpha = base * if v.hover == Some(Hit::Row(i)) { 0.13 } else { 0.07 };
        c.rect(16.0, y, MAX_W - 32.0, ROW_STEP - 5.0, 12.0, th.text);
        c.alpha = base;
        let flat = label.split_whitespace().take(40).collect::<Vec<_>>().join(" ");
        c.text_fit(&flat, 28.0, y + 22.5, 12.5, th.text, MAX_W - 60.0);
    }
}

/// Draws the screen if it is one of ours; false lets ui.rs draw it.
pub fn draw(c: &mut Canvas, v: &View, th: &Theme) -> bool {
    match TABS[v.tab] {
        Tab::Agents => {
            if let Some(s) = v.voice {
                let Stage::Pick(text) = &s.stage else { return false };
                c.text_fit(&format!("Send to...  “{text}”"), 22.0, 31.0, 13.0, th.dim, MAX_W - 44.0);
                let labels: Vec<&str> = v.choices.iter().map(|a| a.1.as_str()).collect();
                if labels.is_empty() {
                    c.text_center("Looking for agents...", MAX_W / 2.0, 140.0, 14.0, th.dim);
                }
                rows(c, v, th, &labels);
                buttons(c, th, &list_buttons(pages_of(labels.len()), Hit::VoiceCancel));
            } else if let Some(d) = v.detail {
                detail(c, d, th);
            } else if let Some(repos) = v.repos {
                c.text("New agent in...", 22.0, 31.0, 15.0, th.text);
                let labels: Vec<&str> = repos.iter().map(|r| r.name.as_str()).collect();
                if labels.is_empty() {
                    c.text_center("Loading your Orca projects...", MAX_W / 2.0, 140.0, 14.0, th.dim);
                }
                rows(c, v, th, &labels);
                buttons(c, th, &list_buttons(pages_of(labels.len()), Hit::Back));
            } else {
                return false;
            }
            true
        }
        Tab::Clipboard => {
            clipboard(c, v, th);
            true
        }
        Tab::Timer => {
            timer_tab(c, v.timer, th);
            true
        }
        Tab::Usage => {
            usage(c, v.usage, th);
            true
        }
        t if is_ask(t) => match (v.voice, v.ask) {
            (None, Some(a)) => {
                ask_tab(c, v, a, t, th);
                true
            }
            _ => false,
        },
        _ => false,
    }
}

fn detail(c: &mut Canvas, d: &Detail, th: &Theme) {
    c.text_fit(&d.title, 22.0, 31.0, 14.0, th.text, MAX_W - 44.0);
    match d.kind {
        DetailKind::Loading => c.text_center("Reading...", MAX_W / 2.0, 140.0, 15.0, th.dim),
        DetailKind::Answering => c.text_center("Sending your answer...", MAX_W / 2.0, 140.0, 15.0, th.dim),
        _ => {
            for (i, line) in d.lines.iter().skip(d.scroll).take(VISIBLE).enumerate() {
                c.text(line, 24.0, 58.0 + i as f32 * LINE_H, 12.0, th.text);
            }
            if d.lines.len() > VISIBLE {
                let track = VISIBLE as f32 * LINE_H;
                let h = (track * VISIBLE as f32 / d.lines.len() as f32).max(16.0);
                let y = 46.0 + (track - h) * d.scroll as f32 / (d.lines.len() - VISIBLE) as f32;
                c.rect(MAX_W - 14.0, y, 4.0, h, 2.0, th.dim);
            }
        }
    }
    buttons(c, th, &detail_buttons(d));
}

fn ask_tab(c: &mut Canvas, v: &View, a: &Ask, tab: Tab, th: &Theme) {
    let (title, hint) = match tab {
        Tab::Research => ("Research", "Press Speak, then name a topic"),
        Tab::Plan => ("Plan", "Press Speak, then describe a goal"),
        _ => ("Chat", "Press Speak and ask me anything"),
    };
    let base = c.alpha;
    c.text(title, 22.0, 29.0, 16.0, th.text);
    if !a.history.is_empty() {
        c.text_center("Clear", MAX_W - 128.0, 28.0, 12.0, th.dim);
    }
    c.alpha = base * if v.hover == Some(Hit::AskMic) { 0.30 } else { 0.18 };
    c.rect(MAX_W - 88.0, 9.0, 72.0, 27.0, 13.5, ACCENT);
    c.alpha = base;
    c.text_center("Speak", MAX_W - 52.0, 27.5, 12.5, th.text);
    if a.busy {
        let msg = if tab == Tab::Research { "Searching the web..." } else { "Thinking..." };
        c.text_center(msg, MAX_W / 2.0, 150.0, 15.0, th.dim);
        return;
    }
    if a.lines.is_empty() {
        c.text_center(hint, MAX_W / 2.0, 150.0, 14.0, th.dim);
        return;
    }
    c.text_fit(&a.prompt, 24.0, 58.0, 12.0, th.dim, MAX_W - 48.0);
    for (i, line) in a.lines.iter().skip(a.scroll).take(ASK_VISIBLE).enumerate() {
        c.text(line, 24.0, 80.0 + i as f32 * LINE_H, 12.0, th.text);
    }
    if a.lines.len() > ASK_VISIBLE {
        let track = ASK_VISIBLE as f32 * LINE_H;
        let h = (track * ASK_VISIBLE as f32 / a.lines.len() as f32).max(16.0);
        let y = 68.0 + (track - h) * a.scroll as f32 / (a.lines.len() - ASK_VISIBLE) as f32;
        c.rect(MAX_W - 14.0, y, 4.0, h, 2.0, th.dim);
    }
}

fn clipboard(c: &mut Canvas, v: &View, th: &Theme) {
    c.text("Clipboard", 22.0, 30.0, 16.0, th.text);
    if v.clips.is_empty() {
        let msg = if v.cfg.clipboard { "Text you copy shows up here" } else { "Clipboard history is off (see Settings)" };
        c.text_center(msg, MAX_W / 2.0, 150.0, 13.0, th.dim);
        return;
    }
    c.text_center("Clear", MAX_W - 46.0, 29.0, 12.0, th.dim);
    let n = pages_of(v.clips.len());
    if n > 1 {
        c.text_center(&format!("{} / {n}  ›", v.page.min(n - 1) + 1), MAX_W - 122.0, 29.0, 12.0, th.dim);
    }
    let labels: Vec<&str> = v.clips.iter().map(String::as_str).collect();
    rows(c, v, th, &labels);
}

fn timer_tab(c: &mut Canvas, t: &Timer, th: &Theme) {
    c.text_center(&t.text(), MAX_W / 2.0, 88.0, 58.0, if t.running() { ACCENT } else { th.text });
    let base = c.alpha;
    for (i, m) in PRESETS.iter().enumerate() {
        let x = 30.0 + i as f32 * 82.0;
        let on = t.minutes() == *m;
        c.alpha = base * if on { 0.20 } else { 0.08 };
        c.rect(x + 3.0, 108.0, 68.0, 28.0, 14.0, if on { ACCENT } else { th.text });
        c.alpha = base;
        c.text_center(&format!("{m} min"), x + 37.0, 127.0, 12.0, if on { th.text } else { th.dim });
    }
    c.rect(62.0, 146.0, 124.0, 34.0, 17.0, ACCENT);
    c.text_center(if t.running() { "Pause" } else { "Start" }, 124.0, 168.5, 14.0, 0x04222C);
    c.alpha = base * 0.10;
    c.rect(194.0, 146.0, 124.0, 34.0, 17.0, th.text);
    c.alpha = base;
    c.text_center("Reset", 256.0, 168.5, 14.0, th.text);
}

fn usage(c: &mut Canvas, limits: &[Limit], th: &Theme) {
    if limits.is_empty() {
        c.text_center("Reading your usage from Orca...", MAX_W / 2.0, 100.0, 14.0, th.dim);
        return;
    }
    for (i, l) in limits.iter().take(3).enumerate() {
        let y = 18.0 + i as f32 * 56.0;
        let logo_drawn = logo(&l.provider);
        if let Some(img) = logo_drawn {
            c.rect(22.0, y + 2.0, 40.0, 40.0, 11.0, 0x26262B);
            c.image(img, 28.0, y + 8.0, 28.0, 0.0);
        }
        c.text(&l.label, 74.0, y + 16.0, 12.5, th.text);
        let left = format!("{:.0}% left", (100.0 - l.used).max(0.0));
        let lw = c.width(&left, 12.0);
        c.text(&left, MAX_W - 24.0 - lw, y + 16.0, 12.0, th.dim);
        let color = if l.used > 90.0 { 0xFF453A } else if l.used > 75.0 { 0xFF9F0A } else { ACCENT };
        let w = MAX_W - 98.0;
        c.rect(74.0, y + 23.0, w, 7.0, 3.5, th.border);
        c.rect(74.0, y + 23.0, (w * l.used / 100.0).clamp(7.0, w), 7.0, 3.5, color);
        if !l.resets.is_empty() {
            c.text(&format!("resets {}", l.resets), 74.0, y + 43.0, 10.0, th.dim);
        }
    }
}

pub fn alert(c: &mut Canvas, a: &Alert, th: &Theme) {
    c.rect(9.0, 9.0, 38.0, 38.0, 19.0, 0x26262B);
    match logo(&a.kind) {
        Some(img) => c.image(img, 16.0, 16.0, 24.0, 0.0),
        None => c.rect(22.0, 22.0, 12.0, 12.0, 6.0, a.color),
    }
    c.rect(37.0, 35.0, 13.0, 13.0, 6.5, a.color);
    c.text_fit(&a.title, 58.0, 25.0, 13.0, th.text, 266.0);
    c.text_fit(&a.message, 58.0, 43.0, 11.5, th.dim, 266.0);
}

pub fn timer_pill(c: &mut Canvas, t: &Timer, th: &Theme) {
    c.rect(14.0, 12.0, 12.0, 12.0, 6.0, ACCENT);
    c.rect(17.0, 15.0, 6.0, 6.0, 3.0, th.bg);
    c.text(&t.text(), 36.0, 23.5, 15.0, th.text);
}
