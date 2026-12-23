# Dynamic Island for Ubuntu

A lightweight Dynamic Island in Rust, inspired by the
[Dynamic Island for Windows](https://windhawk.net/mods/dynamic-island-for-windows) Windhawk mod.
CPU-rendered, no GTK, no Electron, no GPU. About 12 MB of RAM and ~0% CPU while idle.

## Screenshots

| Idle | Now playing | Volume |
|:---:|:---:|:---:|
| <img src="assets/screenshots/idle.png" alt="Clock and battery pill" width="190"> | <img src="assets/screenshots/playing.png" alt="Now playing pill with equalizer" width="240"> | <img src="assets/screenshots/volume.png" alt="Volume popup" width="270"> |

| AI agents | An agent needs you |
|:---:|:---:|
| <img src="assets/screenshots/agents.png" alt="Cards for running AI agents" width="400"> | <img src="assets/screenshots/alert.png" alt="Alert saying an agent needs you" width="400"> |

| Approve a command | Read the reply |
|:---:|:---:|
| <img src="assets/screenshots/approve.png" alt="A command waiting for Allow or Deny" width="400"> | <img src="assets/screenshots/reply.png" alt="An agent's last reply" width="400"> |

| Voice request | Usage limits |
|:---:|:---:|
| <img src="assets/screenshots/voice.png" alt="Reviewing a transcribed voice request before sending it" width="400"> | <img src="assets/screenshots/usage.png" alt="Claude and Codex usage limits" width="400"> |

| Clipboard history | Focus timer |
|:---:|:---:|
| <img src="assets/screenshots/clipboard.png" alt="Clipboard history" width="400"> | <img src="assets/screenshots/timer.png" alt="Focus timer" width="400"> |

| Music player | Calendar |
|:---:|:---:|
| <img src="assets/screenshots/media.png" alt="Expanded music player" width="400"> | <img src="assets/screenshots/calendar.png" alt="Month calendar" width="400"> |

| System monitor | Settings |
|:---:|:---:|
| <img src="assets/screenshots/system.png" alt="CPU, RAM, disk and network usage" width="400"> | <img src="assets/screenshots/settings.png" alt="Toggles for effects, FPS and theme" width="400"> |

## Features

- **Idle pill**: clock and battery
- **Now playing**: album art, progress, seek and controls for any MPRIS player
- **AI agents** (with [Orca](https://onorca.dev)): a card per agent with its logo, project, state and activity
  - **Alerts** when an agent finishes or needs you
  - **Allow or deny** a Claude Code permission prompt, after seeing the full command
  - **Read the last reply**, and answer it by voice
  - **Start a new agent by voice**: press `+ New`, pick a project, say the task
- **Voice requests**: from a card, or from anywhere with `Super+Alt+Space`. Speech is recognized
  on your computer with whisper.cpp, and nothing is sent until you press Send
- **Usage**: how much of your Claude and Codex limits is left, as reported by Orca
- **Wake word** (off by default): say "hey island" and the voice panel opens. Also a toggle in Settings
- **Chat, Research and Plan**: ask Claude by voice and read the answer in the island. Research searches the web
- **Clipboard history**: your last 10 copied texts, in memory only
- **Focus timer** that counts down in the pill
- **Calendar**, **system monitor**, **volume popup**, 8 themes and a toggle for every effect
- **Tab hints**: hover a dot at the bottom to see what the tab holds

## Run

```sh
git clone https://github.com/joaopaulocsouza/dynamic-island-for-ubuntu
cd dynamic-island-for-ubuntu
cargo run --release          # try it
./install.sh                 # install, add to the app menu, start on every login
```

`./install.sh` runs `cargo install --path .` (to `~/.cargo/bin/dynamic-island`), so it also
rebuilds and restarts a running island. Run it again after you change the code.

Needs X11 or XWayland (Ubuntu's GNOME has it by default). Optional: `pactl` + `wpctl` for the
volume popup, `curl` for album art served over https, `xclip` for clipboard history.

To enable voice requests (one time, ~160 MB, no sudo; needs `git`, `g++`, `python3-venv`):

```sh
./voice-setup.sh
```

To add the global voice shortcut (`Super+Alt+Space`, GNOME):

```sh
dynamic-island --install-shortcut
```

The Chat, Research and Plan tabs need an Anthropic API key and voice set up (see above):

```sh
mkdir -p ~/.config/dynamic-island
echo 'sk-ant-...' > ~/.config/dynamic-island/anthropic_key
chmod 600 ~/.config/dynamic-island/anthropic_key
```

`ANTHROPIC_API_KEY` also works, but a login start does not see your shell's variables.

## Use

- Hover the island to open it (or click, if "Open on hover" is off).
- Scroll, or click the dots, to switch tabs: Music, Agents, Chat, Research, Plan, Usage, Clipboard, Timer, Calendar, System, Settings.
- Hover a dot to see what its tab holds.
- In Chat, Research and Plan, press **Speak**, say your request, review the text, then **Send**. Scroll a long answer by clicking it.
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
| `agent_alerts` | `true` | Alerts from your agents; checks Orca every 10s, about 6% of one core on an i7-5500U | `false` |
| `clipboard` | `true` | Keep the last 10 copied texts | |
| `wake_word` | `false` | Also a toggle in Settings. Say the wake phrase to open the voice panel. The microphone stays open while idle, and speech is recognized on your computer. Needs voice set up | |
| `wake_phrase` | `"hey island"` | The phrase to listen for, in any language whisper knows | |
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
- `src/wake.rs`: optional wake phrase (loudness gate, then whisper)
- `src/claude.rs`: Chat, Research and Plan requests to the Claude API (through curl)
- `src/clipboard.rs`, `src/timer.rs`, `src/shortcut.rs`: clipboard history, focus timer, global shortcut
- `src/config.rs`: settings file
- `install.sh`: install, app menu entry, icon and autostart

`cargo test` runs the tests.

Agent logos in `assets/agents/` come from [LobeHub Icons](https://github.com/lobehub/lobe-icons) (MIT);
the marks belong to their respective owners.
