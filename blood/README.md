# Editor pilot in Blood

A small editor written in [Blood](https://blood-lang.org), with its own text editor component. It opens a folder, shows a file tree, and opens, edits and saves files, with syntax colors for Go. The Go app in the repo root does not use this code.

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
../build/blood-editor ~/path/to/folder
```

On Linux the build works, but the app exits with code 2 because `ui` v0.0.23 cannot open a window when it is an external package ([blood#229](https://github.com/anomalyco/blood/issues/229)).

## Check and measure

```sh
blood check
blood lint
blood test
blood build bench --release -o ../build/blood-bench && ../build/blood-bench
```

The benchmark prints the time to open a file, and the time from a key event to a finished frame description, for 1,000 and 1,000,000 lines. It runs without a window, so it does not include text shaping by the system or GPU work.

## Keys

| Keys | Action |
| --- | --- |
| Cmd+S | Save |
| Cmd+Z, Cmd+Shift+Z | Undo, redo |
| Cmd+C, Cmd+X, Cmd+V, Cmd+A | Copy, cut, paste, select all |
| Arrows with Option or Cmd | Move by word, or to the ends of the line and the file; add Shift to select |
| Option+click, Cmd+Option+Up or Down | Add a cursor |
| Escape | Back to one cursor |
| Cmd+Shift+E, Cmd+1 | Focus the file tree, focus the editor |

## Packages

| Package | Content |
| --- | --- |
| `text` | Buffer, selections, cursor movement, edits, undo |
| `syntax` | Lexers and the incremental highlighter |
| `canvas` | Data types for frames, events and theme values |
| `editor` | The editor component: a document, its scroll position, input and drawing |
| `shell` | The only package with `ui` code: window, input, clipboard, fonts, painting |
| `app` | File tree, files, dialogs, commands |
| `bench` | Benchmarks |

`editor` and `app` describe a frame with `canvas.Frame` and receive `canvas.Event`, so tests need no window. To replace `ui`, write a new `shell`. `app/main.blood` and `bench` also name `ui`, because Blood lets only a `main` provide the window host.

## Add a language

Add a variant to `Language` in `syntax/language.blood`, its file name to `Language.for_file`, and a lexer file next to `golang.blood`. A lexer gets one line and the state at the end of the line before, appends tokens, and returns the state at the end of the line. The compiler lists each `match` that needs the new variant. The highlighter does the rest.

## How the diff view will fit

- **Two linked editors.** `Editor.scroll` is public. The diff view owns two editors, sends the input to the active one, and copies the scroll position to the other.
- **Alignment.** `Editor.rows` is the only place that maps lines to positions on the screen. A row gets a kind: a document line, or a filler row where the other side has more lines. The scroll height and the pointer position then use the row count instead of the line count.
- **Inline changes.** Removed lines are a third kind of row, with text from the old document and colors from its own highlighter. Changed lines and words are extra fills under the text, like selections.
- `Document.take_changes` reports the changed lines of each edit, so the diff can update only that part.

## Limits

- Dark theme only. No menus or tooltips.
- The app does not watch the folder. Close and open a folder in the tree to read it again. A save finds a file that changed on disk and asks first.
- Files that are binary or not UTF-8 do not open.
- Tab inserts a tab and does not indent selected lines.
- The editor draws the first 10,000 bytes of a line.
- Screen readers cannot read the editor text.
