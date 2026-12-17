//! Dynamic Island for Ubuntu. An override-redirect X11 window (runs through XWayland on
//! GNOME, which gives Wayland clients no way to position themselves or stay on top).
mod agents;
mod config;
mod data;
mod ui;
mod voice;

use std::{
    error::Error,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};
use tiny_skia::Pixmap;
use ui::{Hit, Tab, View, MAX_H, MAX_W, PAD, TABS};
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
}

fn main() -> Result<(), Box<dyn Error>> {
    let ui = ui::Ui::new()?;
    let mut cfg = config::Config::load();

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

    let (win_w, win_h) = ((MAX_W + 2.0 * PAD) as u16, (MAX_H + 2.0 * PAD) as u16);
    let origin = |c: &config::Config| {
        (
            (screen.width_in_pixels as i32 - win_w as i32) / 2 + c.offset_x,
            c.offset_y - PAD as i32,
        )
    };
    let (wx, wy) = origin(&cfg);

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

    let (tx, rx) = mpsc::channel();
    let ev_tx = tx.clone();
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let want_art = Arc::new(AtomicBool::new(cfg.album_art));
    let stats_on = Arc::new(AtomicBool::new(false));
    data::media_thread(tx.clone(), cmd_rx, want_art.clone());
    data::volume_thread(tx.clone());
    data::stats_thread(tx.clone(), stats_on.clone());
    let agents_on = Arc::new(AtomicBool::new(false));
    agents::thread(tx.clone(), agents_on.clone());
    {
        let conn = conn.clone();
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

    let mut px = Pixmap::new(win_w as u32, win_h as u32).unwrap();
    let mut media: Option<data::Media> = None;
    let mut stats = data::Stats::default();
    let mut agent_list: Vec<agents::Agent> = Vec::new();
    let mut battery = data::battery();
    let mut battery_at = Instant::now();
    let mut volume: Option<(f32, bool, Instant)> = None;
    let mut expanded = false;
    let mut leave_at: Option<Instant> = None;
    let mut tab = 0usize;
    let mut page = 0usize;
    let mut hover: Option<Hit> = None;
    let mut talk: Option<voice::Session> = None;
    let mut talk_id = 0u64;
    let start = Instant::now();
    let mut last_frame = Instant::now();
    let (mut w, mut h, mut vw, mut vh) = (90.0f32, 36.0f32, 0.0f32, 0.0f32);
    let mut dirty = true;
    let mut last_clock = String::new();
    let mut input_rect = (0i16, 0i16, 0u16, 0u16);
    let mut animating = false;

    loop {
        let playing = media.as_ref().is_some_and(|m| m.playing);
        let equalizing = playing && cfg.equalizer && !expanded && volume.is_none();
        let frame = Duration::from_secs_f32(1.0 / cfg.fps as f32);
        let mut wait = if animating {
            frame.saturating_sub(last_frame.elapsed())
        } else if equalizing {
            Duration::from_millis(1000 / 15)
        } else if expanded && playing && TABS[tab] == Tab::Media {
            Duration::from_millis(500)
        } else {
            Duration::from_secs(1)
        };
        for t in [leave_at, volume.map(|v| v.2)].into_iter().flatten() {
            wait = wait.min(t.saturating_duration_since(Instant::now()));
        }

        let mut next = rx.recv_timeout(wait).ok();
        while let Some(ev) = next {
            match ev {
                Ev::Media(m) => {
                    media = m;
                    dirty = true;
                }
                Ev::Stats(s) => {
                    stats = s;
                    dirty = true;
                }
                Ev::Agents(a) => {
                    dirty |= a != agent_list;
                    agent_list = a;
                    page = page.min(ui::pages(agent_list.len()) - 1);
                }
                Ev::Voice(id, outcome) => {
                    if let Some(t) = &mut talk {
                        t.finish(id, outcome);
                        dirty = true;
                    }
                }
                Ev::Volume(v, muted) => {
                    if cfg.volume_popup {
                        volume = Some((v, muted, Instant::now() + Duration::from_millis(1500)));
                        dirty = true;
                    }
                }
                Ev::X(Event::Expose(_)) => dirty = true,
                Ev::X(Event::EnterNotify(_)) => {
                    leave_at = None;
                    if cfg.expand_on_hover && !expanded {
                        expanded = true;
                        dirty = true;
                        conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))?;
                    }
                }
                Ev::X(Event::MotionNotify(e)) => {
                    let view = View {
                        cfg: &cfg, media: media.as_ref(), stats: &stats, agents: &agent_list, voice: talk.as_ref(), page, hover,
                        battery, volume: None, expanded, tab, now: chrono::Local::now(), t: 0.0,
                    };
                    let h = ui::hit(&view, e.event_x as f32 - (win_w as f32 - MAX_W) / 2.0, e.event_y as f32 - PAD);
                    dirty |= h != hover;
                    hover = h;
                }
                Ev::X(Event::LeaveNotify(_)) => {
                    dirty |= hover.take().is_some();
                    // stay open while a voice message is in progress
                    if expanded && talk.is_none() {
                        leave_at = Some(Instant::now() + Duration::from_millis(350));
                    }
                }
                Ev::X(Event::ButtonPress(b)) => {
                    dirty = true;
                    if !expanded {
                        if b.detail == 1 {
                            expanded = true;
                        }
                    } else if (b.detail == 4 || b.detail == 5) && talk.is_none() {
                        let step = if b.detail == 4 { TABS.len() - 1 } else { 1 };
                        tab = (tab + step) % TABS.len();
                    } else if b.detail == 1 {
                        let view = View {
                            cfg: &cfg, media: media.as_ref(), stats: &stats, agents: &agent_list, voice: talk.as_ref(), page, hover, battery, volume: None,
                            expanded, tab, now: chrono::Local::now(), t: 0.0,
                        };
                        let x = b.event_x as f32 - (win_w as f32 - MAX_W) / 2.0;
                        let y = b.event_y as f32 - PAD;
                        let send = |c| drop(cmd_tx.send(c));
                        match ui::hit(&view, x, y) {
                            Some(Hit::Tab(i)) => tab = i,
                            Some(Hit::Previous) => send(data::Cmd::Previous),
                            Some(Hit::PlayPause) => send(data::Cmd::PlayPause),
                            Some(Hit::Next) => send(data::Cmd::Next),
                            Some(Hit::Seek) => send(data::Cmd::Seek((x - ui::SEEK_X) / ui::SEEK_W)),
                            Some(Hit::Toggle(i)) => {
                                ui::toggle(&mut cfg, i);
                                cfg.save();
                                want_art.store(cfg.album_art, Ordering::Relaxed);
                                if !cfg.volume_popup {
                                    volume = None;
                                }
                            }
                            Some(Hit::Agent(i)) => {
                                if let Some(pane) = agent_list[i].pane.clone() {
                                    agents::focus(pane);
                                    expanded = false;
                                }
                            }
                            Some(Hit::Folder(i)) => {
                                if let Some(path) = agent_list[i].path.clone() {
                                    agents::open_folder(path);
                                    expanded = false;
                                }
                            }
                            Some(Hit::Page) => page = (page + 1) % ui::pages(agent_list.len()),
                            Some(Hit::Mic(i)) => {
                                let a = &agent_list[i];
                                if let Some(pane) = a.pane.clone() {
                                    talk_id += 1;
                                    talk = Some(voice::Session::start(pane, a.title.clone(), talk_id));
                                }
                            }
                            Some(Hit::VoiceCancel) => {
                                if let Some(t) = talk.take() {
                                    t.cancel();
                                }
                            }
                            Some(Hit::VoiceRetry) => {
                                if let Some(t) = &mut talk {
                                    t.retry();
                                }
                            }
                            Some(Hit::VoiceConfirm) => {
                                if talk.as_mut().is_some_and(|t| !t.confirm(&ev_tx)) {
                                    talk = None;
                                }
                            }
                            None => {}
                        }
                    }
                }
                Ev::X(_) => {}
            }
            next = rx.try_recv().ok();
        }

        if let Some(t) = talk.as_mut().filter(|t| t.timed_out()) {
            t.confirm(&ev_tx);
            dirty = true;
        }
        dirty |= matches!(&talk, Some(voice::Session { stage: voice::Stage::Recording { .. }, .. }));

        let now = Instant::now();
        if leave_at.is_some_and(|t| now >= t) {
            leave_at = None;
            expanded = false;
            dirty = true;
        }
        if volume.is_some_and(|v| now >= v.2) {
            volume = None;
            dirty = true;
        }
        if battery_at.elapsed() > Duration::from_secs(30) {
            battery_at = now;
            let b = data::battery();
            dirty |= b != battery;
            battery = b;
        }
        agents_on.store(expanded && TABS[tab] == Tab::Agents, Ordering::Relaxed);
        stats_on.store(expanded && TABS[tab] == Tab::System, Ordering::Relaxed);

        let view = View {
            cfg: &cfg,
            media: media.as_ref(),
            stats: &stats,
            agents: &agent_list,
            voice: talk.as_ref(),
            page,
            hover,
            battery,
            volume: volume.map(|v| (v.0, v.1)),
            expanded,
            tab,
            now: chrono::Local::now(),
            t: start.elapsed().as_secs_f32(),
        };
        let clock = ui::clock_text(&view);
        let playing = media.as_ref().is_some_and(|m| m.playing);
        dirty |= clock != last_clock
            || (playing && cfg.equalizer && !expanded && volume.is_none())
            || (playing && expanded && TABS[tab] == Tab::Media);
        last_clock = clock;

        let (tw, th) = ui::target_size(&view);
        if (w, h) != (tw, th) {
            if cfg.animations {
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
            dirty = false;
            last_frame = Instant::now();
            ui.draw(&mut px, &view, w, h);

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
    }
}
