# TARS

A small, fast, local assistant for your Linux desktop. Press a hotkey, type (or say) what you want in plain, sloppy English, and it opens things, finds files, moves them around and controls your laptop. Nothing leaves your machine.

```
❯ pu dwn and find the pdf with smtg about sdlc
❯ move the last download to a new folder called notes in work and unzip it
❯ pu yt, claude n gmail
❯ mute
```

It's built to stay out of the way: the core wakes up when you call it (~20 ms), uses ~2 MB of RAM, and exits when idle. Anything that changes files is shown as a plan you approve first, and can be undone.

## What it does

| | |
|---|---|
| **Open** | sites by nickname (`yt`, `gpt`, `drive`…; add your own), apps, folders, files, the newest download. Unknown names open the first web result (`pu krillion`). |
| **Search** | inside PDFs, docs, zips and plain files, by content and name. `search …` / `look for …` without anything file-ish goes to Google; `… on yt` searches YouTube. |
| **Files** | move, new folder, trash, unzip, in any combination: `move the last 3 downloads to a new reports folder`. Shown as lettered steps: `yes`, `no`, `skip b`, `mod a ~/other/path`. `undo` reverses the whole plan. |
| **Laptop** | `take an ss`, `mute` / `unmute`, `vpn on/off`, `keyboard light on/dim/off`, `sleep`, `shut down` / `restart` (only after you type `sure`). |
| **Shell** | `run <command>`: read-only commands run straight away, anything else asks first, dangerous ones never run. |
| **Voice** | hold a key, talk, let go. Offline (whisper.cpp), fillers like "um" removed. |
| **Your commands** | name → exact shell command, in settings. |

### Understands how people actually type
Slang and abbreviations (`pu`, `dwn`, `smtg`, `gimme`, `n`, `rq`, `ngl`…), typos (`opne my dowloads`), no commas (`pu spotify claude gmail`), "the 2nd one", "it", "that", and folders by lazy names (`garden project` → `garden_planning_project`). If it isn't sure, it asks or does nothing; it never guesses on file changes. `tars parse "…"` shows how it read a sentence without doing anything.

### Safety
- Every file change is a plan you approve; nothing is ever overwritten; `rm` is never used (trash only, undoable).
- Never touches anything outside your home folder, your keys (`~/.ssh`, `~/.gnupg`), or folders you mark **protected** in settings.
- `run` blocks `sudo`, `rm`, `dd`, `mkfs`, fork bombs, piping into a shell, writes to system folders, and anything on your own forbidden list.
- Zip bombs and unzips that won't fit are refused; big plans (10+ files, 1 GB+, cross-drive copies) are flagged before you approve.
- The core runs capped at 2 CPU cores and 1.5 GB RAM at low priority, so it can't slow your machine down.

## Requirements
- Linux with **systemd** and **GNOME** (Wayland or X11). Tested on Ubuntu 24.04. Fedora/Arch with GNOME should work; see [Other desktops](#other-desktops).
- ~3 GB free while building (deletable afterwards with `./cleanup.sh`); ~70 MB once installed (most of it the optional voice model).

## Install
```bash
git clone <this repo> tars && cd tars
./deps.sh       # build tools, GTK 4, Rust, search helpers (asks for sudo)
./install.sh    # builds and installs for your user only
```
`install.sh` asks a few things: your main work folder, whether to download the voice model (~57 MB), and optional GNOME tweaks (Super+Tab hotkey, centred windows, Super-to-talk). `./install.sh --yes` takes the defaults.

Then press **Super+Tab** (or click the ▮▮▮▮ icon in the top bar) and type `pu yt`.

Free the build files afterwards: `./cleanup.sh`. Remove everything: `./uninstall.sh`.

## Using the window
- **Enter** sends, **Shift+Enter** new line, **↑/↓** previous commands, **Esc** hides it (it stays running, so it opens instantly).
- The newest answer is right under the prompt; the last two are shown.
- `H` (or the H button): numbered history, newest first. Type a number + Enter to put that command back in the prompt.
- `clear` / `clr` wipes the screen and history. `min` shrinks to a small square (double-click to restore). `hide` minimises. `settings` opens settings. `quit` exits.
- Pages open as tabs in your current Chrome window; end with `new window` for a separate one, or `in firefox` / `in tor`.
- Drag any edge to resize.

## Settings
Type `settings` in the window. Saved to `~/tars/persistent/` (plain text, also editable by hand):

| file | what |
|---|---|
| `config.toml` | name (also becomes your terminal command), work folder, VPN, idle timeout, protected folders, forbidden commands, custom commands |
| `ui.toml` | colours (terminal green, amber, catppuccin, nord, gruvbox, mono), opacity, font size, history size, talk key |
| `sites.toml` | your site nicknames (`tars set site uni https://…` adds one) |
| `undo.jsonl`, `session.json`, `history.json` | undo log, "it"/"the 2nd one", command history |

## Voice
Hold the talk key while the window is focused, speak, let go; the text appears on the prompt line as you talk. Default key is left **Super**, which GNOME also uses for Activities: either let the installer move Activities to right Super, or pick Right Ctrl in settings. Model: `~/tars/models/ggml-base.en-q5_1.bin` (swap in `small.en` for better accuracy).

## Layout
```
core/       the assistant (Rust, no GUI): language parsing, plans, undo, search, system controls
ui/         the window + top-bar icon + voice (Rust, GTK 4, whisper.cpp)
systemd/    socket activation: the core starts on demand and exits when idle
deps.sh     install build dependencies          install.sh   build + install
cleanup.sh  delete build files after install    uninstall.sh remove TARS
```
The window talks to the core over a Unix socket with one-line JSON replies, so you can also drive it from a terminal: `tars move the last download to work`, `tars --json status`.

Develop: edit, then `./install.sh` again (incremental builds take seconds). Language tests: `cd core && cargo test` (~200 real phrasings; add a line to `CASES` in `core/src/lang.rs` whenever it misreads you).

## Other desktops
| | |
|---|---|
| Fedora / Arch GNOME | works; the top-bar icon needs the AppIndicator GNOME extension |
| KDE Plasma | mostly works (icon native); screenshots need `spectacle` instead of `gnome-screenshot`; GNOME tweaks are skipped |
| no systemd (Void, Alpine, Devuan) | the on-demand core needs another way to start (`tars daemon`) |
| needs | PipeWire (`wpctl`) for mute, NetworkManager for VPN, UPower for keyboard light, `rga` for searching inside files; each just reports an error if missing |

## License
MIT
