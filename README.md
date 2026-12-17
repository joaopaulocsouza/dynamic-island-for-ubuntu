# Dynamic Island for Ubuntu

A lightweight Dynamic Island in Rust, inspired by the
[Dynamic Island for Windows](https://windhawk.net/mods/dynamic-island-for-windows) Windhawk mod.
CPU-rendered, no GTK, no Electron, no GPU. About 12 MB of RAM and ~0% CPU while idle.

## Screenshots

| Idle | Now playing | Volume |
|:---:|:---:|:---:|
| <img src="assets/screenshots/idle.png" alt="Clock and battery pill" width="190"> | <img src="assets/screenshots/playing.png" alt="Now playing pill with equalizer" width="240"> | <img src="assets/screenshots/volume.png" alt="Volume popup" width="270"> |

| AI agents | Voice request |
|:---:|:---:|
| <img src="assets/screenshots/agents.png" alt="Cards for running AI agents" width="400"> | <img src="assets/screenshots/voice.png" alt="Reviewing a transcribed voice request before sending it" width="400"> |

| Music player | Calendar |
|:---:|:---:|
| <img src="assets/screenshots/media.png" alt="Expanded music player" width="400"> | <img src="assets/screenshots/calendar.png" alt="Month calendar" width="400"> |

| System monitor | Settings |
|:---:|:---:|
| <img src="assets/screenshots/system.png" alt="CPU, RAM, disk and network usage" width="400"> | <img src="assets/screenshots/settings.png" alt="Toggles for effects, FPS and theme" width="400"> |

## Features

- **Idle pill**: clock and battery
- **Now playing**: title and equalizer in the pill; expanded player with album art, progress,
  seek, previous / play-pause / next (any MPRIS player: Spotify, Firefox, Chrome, VLC, ...)
- **Calendar** of the current month
- **System monitor**: CPU, RAM, disk, network speed (sampled only while visible)
- **AI agents**: a card per running agent with its logo, project, current activity and how long
  it has been working or done; click a card to jump to its terminal in [Orca](https://onorca.dev),
  or the folder button to open the project. Agents in other terminals (Claude, Codex, Gemini,
  OpenCode, Aider, ...) are listed too, without the jump
- **Voice requests**: press the microphone on an agent card, speak, review the text, press Send.
  Speech is recognized on your computer with whisper.cpp, in any language it supports
- **Volume popup** when the system volume changes
- **8 themes** and a **settings tab** to turn effects on and off

## Run

```sh
git clone https://github.com/joaopaulocsouza/dynamic-island-for-ubuntu
cd dynamic-island-for-ubuntu
cargo run --release          # try it
cargo install --path .       # install to ~/.cargo/bin/dynamic-island
```

Needs X11 or XWayland (Ubuntu's GNOME has it by default). Optional: `pactl` + `wpctl` for the
volume popup, `curl` for album art served over https.

To enable voice requests (one time, ~160 MB, no sudo; needs `git`, `g++`, `python3-venv`):

```sh
./voice-setup.sh
```

To start it on login:

```sh
mkdir -p ~/.config/autostart
printf '[Desktop Entry]\nType=Application\nName=Dynamic Island\nExec=%s/.cargo/bin/dynamic-island\n' "$HOME" \
  > ~/.config/autostart/dynamic-island.desktop
```

## Use

- Hover the island to open it (or click, if "Open on hover" is off).
- Scroll, or click the dots, to switch tabs: Music, Agents, Calendar, System, Settings.
- Move the mouse away to close it.
- Quit with `pkill -x dynamic-island`.

## Configuration

Use the Settings tab (last dot), or edit `~/.config/dynamic-island/config.toml` and restart.

| Key | Default | What it does | For a slow PC |
|---|---|---|---|
| `animations` | `true` | Spring animation when opening and closing | `false` |
| `shadow` | `true` | Soft shadow around the island | `false` |
| `transparency` | `true` | Slightly see-through background | `false` |
| `equalizer` | `true` | Moving bars while music plays (the main constant cost) | `false` |
| `album_art` | `true` | Download / decode and draw cover art | `false` |
| `fps` | `60` | Frame rate of animations (10-144) | `30` |
| `volume_popup` | `true` | Show volume changes in the island | |
| `expand_on_hover` | `true` | Open on hover instead of on click | |
| `show_seconds` | `false` | Seconds in the clock | |
| `theme` | `0` | 0 Obsidian, 1 Graphite, 2 Slate, 3 Nord, 4 Evergreen, 5 Espresso, 6 Plum, 7 Porcelain | |
| `offset_x` | `0` | Pixels right (negative: left) of the screen center | |
| `offset_y` | `36` | Pixels from the top of the screen (36 = just under the GNOME top bar) | |

## Code

- `src/main.rs`: X11 window and event loop
- `src/ui.rs`: drawing and click areas
- `src/data.rs`: media, volume, system stats, battery
- `src/agents.rs`: running AI agents (Orca CLI + `/proc`)
- `src/voice.rs`: microphone recording and local speech-to-text
- `src/config.rs`: settings file

`cargo test` runs the tests.

Agent logos in `assets/agents/` come from [LobeHub Icons](https://github.com/lobehub/lobe-icons) (MIT);
the marks belong to their respective owners.
