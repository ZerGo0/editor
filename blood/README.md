# Editor in Blood

The rewrite of the editor in [Blood](https://blood-lang.org), with its own text editor component. It opens a folder, edits files in tabs and groups with syntax colors for Go, changes files in the tree, keeps unsaved text after a crash, and has a local history, commands, keys, settings, themes and session restore. The Go app in the repo root does not use this code. [PARITY.md](PARITY.md) lists what works and what is missing.

The pinned Blood version is **0.0.23** (`workspace.blood`). Blood is pre-alpha: read the release notes before you change the version.

## Install Blood on a Mac with Apple Silicon

You need macOS 15 or newer, and Xcode Command Line Tools 16.3 or newer.

```sh
xcode-select --install
curl -fsSLO https://github.com/anomalyco/blood/raw/v0.0.23/tools/install/install.sh
sh install.sh --version 0.0.23
export PATH="$HOME/.blood/bin:$PATH"
```

On Linux x86_64 (apt), run `./agent-github-bot-setup.sh` in the repo root instead.

## Build and run

Run these commands in `blood/`:

```sh
blood pkg fetch
mkdir -p ../build
blood build app --release -o ../build/blood-editor
ln -sfn ../blood/resources ../build/resources
../build/blood-editor ~/path/to/folder
```

Without a folder, the app opens the last one. It reads icons and fonts from the `resources` folder next to the binary.

## User data

The app does not share files with the Go app, but the file formats are the same.

| Content | macOS | Linux |
| --- | --- | --- |
| `settings.json`, `keybindings.json`, `session.json`, `window-state.json`, `Backups`, `Recovered`, `History` | `~/Library/Application Support/Editor Blood` | `~/.config/Editor Blood` |
| `editor.log`, `crash.log` | `~/Library/Logs/Editor Blood` | `~/.config/Editor Blood/logs` |

Folder settings are in `.editor/settings.json` of the open folder, as in the Go app.

| Variable | Use |
| --- | --- |
| `EDITOR_BLOOD_DATA` | Folder for all user data and logs |
| `EDITOR_BLOOD_RESOURCES` | Folder with the icons and fonts |
| `EDITOR_BLOOD_SCREENSHOT` | macOS: saves a PNG of the window after the first frame |
| `EDITOR_BLOOD_PROBE` | macOS, for checks: writes the menu bar to the log, opens a context menu with a real right click, and runs one command from the menu bar |

## Check and measure

```sh
blood check
blood lint
blood test
blood build bench --release -o ../build/blood-bench && ../build/blood-bench
```

The benchmark prints the time to start the app without a window, to open and filter the command palette, to switch tabs, to open a folder with 10,000 files, to open a file, and from a key event to a finished frame description, for 1,000 and 1,000,000 lines. It does not include text shaping by the system or GPU work.

`blood lint` also prints advice for `vendor/ui`. That code is a copy of Blood's `ui` and stays as it is. A warning in our packages makes the command fail.

`.github/workflows/blood.yml` runs the checks on macOS with Apple Silicon, builds the app, runs the window check and saves the screenshots and logs in the `window` artifact. Each step also runs when an earlier one fails, except the window check, which needs the build. `tools/ci-step.sh` runs a step and writes its first errors to the job summary.

### Window check

`tools/check-window.sh <binary> <output folder>` starts the app with a test folder. All data stays in a temporary folder. It fails if the app draws no frame, closes, or shows a blank window. It also checks:

- **macOS:** the native menu bar, a context menu after a right click, and a command from the menu bar.
- **Linux:** unsaved text comes back after `kill -9`, and the file on disk does not change. It needs `xvfb`, `xdotool` and `imagemagick`.

## Data safety

- **Save:** writes a temporary file in the same folder, syncs it, and renames it over the old file. Permissions, symlinks, encoding and line endings stay the same. If a step fails, the old file stays and the text stays unsaved.
- **Change on disk:** a file without changes loads the new text, and the old text goes to the local history. A file with changes is marked, and a save asks first.
- **Crash:** unsaved text goes to `Backups` about one second after the last edit, and comes back at the next start. A damaged backup goes to `Recovered`.
- **Delete:** moves to the Trash of the system. Undo brings the file back.

## Keys

The app uses the keys of VS Code, and `keybindings.json` changes them. The command palette (Cmd+Shift+P) shows each command with its key. On Linux, Ctrl is Cmd.

## Packages

| Package | Content |
| --- | --- |
| `text` | Buffer, selections, cursor movement, edits, undo |
| `syntax` | Lexers and the incremental highlighter |
| `canvas` | Data types for frames, events and measurements |
| `design` | Palettes, sizes and basic components |
| `fileicons` | File and folder icons by name |
| `jsonc` | JSON with comments: parse, and edit in place |
| `settings` | Setting definitions, user and folder values |
| `command`, `keymap` | Command registry; keys, `when` conditions, VS Code import |
| `fuzzy` | Fuzzy match and score |
| `session` | Session, window position and recent files |
| `applog` | Log files and the crash log |
| `documents` | Load files; atomic saves, encoding, changes on disk |
| `backup` | Copies of unsaved text |
| `history`, `editorconfig` | Local history; `.editorconfig` rules |
| `layout` | Tabs, groups and splits |
| `glob`, `fileops` | File patterns; create, move, copy, trash and undo |
| `editor` | The editor component and the one-line text field |
| `quick`, `menus`, `explorer`, `preferences` | Pickers, menus, file tree, settings view |
| `native` | macOS code (AppKit) that needs no window: menu bar, appearance, display changes, Trash |
| `shell` | The only package with `ui` code: window (also its macOS code), input, dialogs, clipboard, fonts, images, painting |
| `vendor/ui` | Our copy of Blood's `ui`; `UPSTREAM.md` lists the source and the local changes |
| `app` | Commands, layout, dialogs, start and quit |
| `bench` | Benchmarks |

The views describe a frame with `canvas.Frame` and receive `canvas.Event`, so tests need no window. To replace `ui`, write a new `shell`. `app/main.blood` and `bench` also name `ui`, because Blood lets only a `main` provide the window host.

## Add a language

Add a variant to `Language` in `syntax/language.blood`, its file name to `Language.for_file`, and a lexer file next to `golang.blood`. A lexer gets one line and the state at the end of the line before, appends tokens, and returns the state at the end of the line. The compiler lists each `match` that needs the new variant. The highlighter does the rest.

## How the diff view will fit

- **Two linked editors.** `Editor.scroll` is public. The diff view owns two editors, sends the input to the active one, and copies the scroll position to the other.
- **Alignment.** `Editor.rows` is the only place that maps lines to positions on the screen. A row gets a kind: a document line, or a filler row where the other side has more lines. The scroll height and the pointer position then use the row count instead of the line count.
- **Inline changes.** Removed lines are a third kind of row, with text from the old document and colors from its own highlighter. Changed lines and words are extra fills under the text, like selections.
- `Document.take_changes` reports the changed lines of each edit, so the diff can update only that part.

## Limits

- On Linux, the menu bar and the path pickers are in the window, and the `System` theme is dark.
- The settings view marks the settings that have no effect yet.
- Files that are binary or not UTF-8 or UTF-16 do not open.
- Compare and the local history show a version in a read-only editor. There is no diff view yet.
- Backups are written on the UI thread. A very large unsaved file can stop typing for a moment.
- The Open Editors list shows 9 rows.
- Two copies of the app on the same folder share its backups and session. A copy writes a missing backup again, but the last one that writes wins.
- Tab does not indent selected lines.
- The editor draws the first 10,000 bytes of a line.
- Screen readers cannot read the editor text.
- The scroll bars of the file tree and the settings view cannot be dragged.
- On Linux, zoom also changes the size of the window.
