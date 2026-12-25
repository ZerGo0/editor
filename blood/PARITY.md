# Feature parity

User-visible features of the Go app, and their state in `blood/`.

- **State:** `done`, `partial` (the note says what works or what is missing) or `missing`.
- **Phase:** the phase that finished the feature, or that will finish it.

| Phase | Scope | Done | Partial | Missing |
|---|---|---|---|---|
| 2 | macOS CI, design, commands and keys, menus, settings, session, logs | 37 | 0 | 0 |
| 3 | Own window layer, data safety, tabs and groups, file tree, local history, EditorConfig (this phase) | 37 | 0 | 0 |
| 4 | Text editing, editor display, languages | 0 | 22 | 32 |
| 5 | More windows, notifications, search, symbols, the rest of the workspace | 0 | 41 | 35 |
| 6 | Diff view and Git | 0 | 1 | 68 |
| 7 | GitHub, media viewers, Markdown preview, review | 0 | 2 | 47 |
| 8 | Packaging, updates, command line tool, telemetry, and the rest of the macOS features | 0 | 3 | 15 |
| | **All 340 features** | 74 | 69 | 197 |

## Window and app

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| One window per project folder; opening an open folder focuses it | `internal/app/app.go` | missing | 5 | |
| New Window shows the Welcome window | `internal/app/welcome.go` | missing | 5 | |
| Welcome window buttons: Open Folder, Open File, New File, Settings, Keyboard Shortcuts | `internal/app/welcome.go` | partial | 5 | Start page in the same window with Open Folder and Open File |
| Recent projects list in Welcome: open, remove, keyboard delete, mark missing folders | `internal/app/welcome.go` | partial | 5 | List and open only |
| Drop files or folders on the Welcome window to open them | `internal/app/welcome.go` | missing | 8 | |
| Open Folder and Open File dialogs | `internal/app/shell.go` | done | 3 | Native on macOS; path picker in the window on Linux |
| Open Recent picker of folders and files, with remove and open in new window | `internal/workspace/openrecent.go` | partial | 5 | Folders and files are in two pickers; no remove |
| Opening a folder from a project window replaces it, after the save prompt | `internal/app/shell.go` | done | 3 | |
| Notice when a path to open is missing or fails, with remove from recents | `internal/app/unopened.go` | partial | 5 | Notice; a missing folder leaves the recent list without a question |
| Single running instance: a second launch opens its paths in the running app | `main.go` | missing | 8 | |
| Open files and folders sent by macOS (Finder, Dock) | `internal/app/shell.go` | missing | 8 | |
| Close Window and Quit, with a prompt for unsaved files | `internal/app/app.go` | done | 2 | |
| Native menu bar: Editor, File, Edit, Selection, View, Go, Git, Window, Help, with enabled and checked states | `internal/app/menu.go` | partial | 8 | Native on macOS, in the window on Linux; the Window menu has only the items of Blood |
| Open Recent menu with Clear Recent | `internal/app/menu.go` | missing | 5 | |
| Full screen toggle with Enter or Exit label | `internal/app/menu.go` | partial | 8 | macOS menu item; the label does not change |
| Inset title bar with traffic lights and window drag | `internal/workspace/titlebar.go` | missing | 8 | |
| Title bar Back and Forward buttons with a history menu | `internal/workspace/titlebar.go` | missing | 5 | |
| Title bar command center opens Search Everywhere; its menu lists the parent folders | `internal/workspace/titlebar.go` | partial | 5 | Opens the command palette |
| Title bar buttons: toggle side bar, toggle panel, split right | `internal/workspace/titlebar.go` | partial | 5 | Side bar and settings only |
| Window title shows the active file and project | `internal/workspace/titlebar.go` | done | 2 | |
| Zoom in, zoom out and reset for all windows (window.zoomLevel) | `internal/app/commands.go` | done | 2 | |
| Status bar with items; hide or show items from its menu | `internal/workspace/status.go` | partial | 5 | Items without the menu to hide them |
| Notification toasts with action buttons and progress with Cancel | `internal/workspace/notify.go` | partial | 5 | One notice at a time, without actions or progress |
| Notification center: list, unread count, clear one or all, hide, focus toast | `internal/workspace/notices` | missing | 5 | |
| Do Not Disturb mode shows only error toasts | `internal/workspace/notify.go` | missing | 5 | |
| Focus next and previous part, and focus into the side bar | `internal/workspace/focus.go` | partial | 5 | Focus into the side bar and the editor |
| Empty editor watermark with shortcuts to main commands | `internal/workspace/watermark.go` | done | 2 | |

## Design and themes

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Color themes System, Light, Dark, High Contrast Dark, High Contrast Light (workbench.colorTheme) | `internal/design/token` | done | 3 | System follows macOS; on Linux it is dark |
| Follow the macOS accent color | `internal/design/token` | done | 3 | |
| Use high contrast while macOS Increase Contrast is on (window.autoDetectHighContrast) | `internal/workspace` | done | 3 | |
| Text and icons keep WCAG AA contrast | `internal/design/token` | done | 2 | |
| No animations: every change shows on the next frame | `internal/design` | done | 2 | |
| Buttons, icon buttons, split buttons, toggles with hover, pressed, focus and disabled states | `internal/design/action` | partial | 5 | No split buttons; no keyboard focus on buttons outside dialogs |
| Tooltips with the shortcut on controls | `internal/design/action` | done | 2 | |
| Text inputs, text areas and search fields with inline toggles and errors | `internal/design/field` | partial | 4 | One-line fields; no inline toggles |
| Checkboxes, switches, selects and popover menus | `internal/design/action` | partial | 5 | Switches, selects and menus; no checkboxes |
| Virtual lists and trees with keyboard selection, match highlight and row actions | `internal/design/list` | partial | 5 | No row actions |
| Resizable split views and stacked collapsible sections with keyboard sashes | `internal/design/pane` | partial | 5 | Side bar and editor sashes with the pointer only |
| Loading, skeleton, empty, error and notice states | `internal/design/feedback` | partial | 5 | Empty, error and notice states |
| Dialogs and confirm prompts | `internal/design/dialog` | done | 2 | |
| Quick pick and searchable picker dialogs with preview | `internal/design/quickinput, internal/design/picker` | partial | 5 | No preview pane |
| Overlay scrollbars that can be dragged | `internal/design/scrollbar` | partial | 5 | Can be dragged in the editor only |
| File icons by name and type (Material icon theme) | `internal/fileicons` | done | 2 | |
| Bundled editor font OpenMono Nerd | `resources` | done | 2 | |

## Commands and keys

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Command palette with all commands, recently used first | `internal/search/finder, internal/command` | done | 2 | |
| Commands to show and focus each view: Explorer, Source Control, GitHub, Problems, TODO | `internal/app/commands.go` | partial | 5 | Explorer only |
| Fuzzy matching with highlighted letters | `internal/fuzzy` | done | 2 | |
| VS Code command ids and titles, with aliases for old ids | `internal/keymap/commands.go` | done | 2 | |
| Keymap presets VS Code macOS and VS Code Windows/Linux (keyboard.keymap) | `internal/keymap/defaults.go` | done | 2 | |
| JetBrains style default keys: Go to File, Replace in Files, Recent Files, Find Usages, hide tool windows | `internal/keymap/defaults.go` | partial | 5 | The keys are in the keymap; most of the commands are missing |
| Double Shift opens Search Everywhere | `internal/workspace/search.go` | missing | 5 | |
| Two-stroke chord shortcuts, with a notice for an unknown chord | `internal/workspace/keys.go` | done | 2 | |
| When clauses decide which binding applies | `internal/keymap/when` | done | 2 | |
| User keybindings.json: add, override and remove bindings | `internal/keymap/keymap.go` | done | 2 | |
| Run several commands from one key (runCommands) | `internal/keymap/runcommands.go` | done | 2 | |
| Keybinding args for quickOpen and cursorMove | `internal/keymap/commands.go` | partial | 5 | cursorMove only |
| Errors in keybindings.json show with line and column and a button to open it | `internal/keymap/entryerrors.go, internal/workspace/confignotice.go` | partial | 5 | Notice without the button |
| keybindings.json reloads when it changes on disk | `internal/app/config.go` | partial | 5 | Reloads on save in the app and when the window gets focus |
| Keyboard Shortcuts editor with command, key, when and source columns | `internal/prefs/keys.go` | missing | 5 | |
| Search shortcuts by name, id, key or @source, or by recording keys | `internal/prefs/keys.go` | missing | 5 | |
| Add, change, remove and reset a binding by recording keys, with conflict hint | `internal/prefs/keys.go` | missing | 5 | |
| Copy a command id from the shortcuts editor | `internal/prefs/keys.go` | missing | 5 | |
| Keyboard dispatch by character or key position (keyboard.dispatch) | `internal/keymap/settings.go` | missing | 8 | The setting is stored; Blood does not report the key position |
| Import VS Code, Insiders or VSCodium keybindings with a report of skipped entries | `internal/keymap/vscodeimport` | partial | 5 | Imports the first product that it finds; the log file has the full report |

## Settings

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Settings UI with categories and search, including @modified and @id: | `internal/prefs/settings.go` | partial | 5 | No @modified or @id: filter |
| User and Folder scopes; folder values in .editor/settings.json override user values | `internal/workspace/foldersettings.go, internal/settings` | done | 2 | |
| Open user or folder settings as JSON (with comments) | `internal/workspace, internal/jsonc` | done | 2 | |
| Reset a setting, copy its id or JSON, show only modified | `internal/prefs/settings.go` | partial | 5 | Reset only |
| Value checks: type, range, allowed options; errors show in the UI and as a notice | `internal/settings/settings.go` | done | 2 | |
| Settings apply live, also after outside edits to the files | `internal/app/config.go` | partial | 5 | Outside edits apply when the window gets focus |
| Some settings are app wide and cannot be set per folder | `internal/settings/settings.go` | done | 2 | |
| Edits from the UI keep comments and layout of the JSON file | `internal/jsonc` | done | 2 | |
| Text Editor settings group (editor.*, diffEditor.wordWrap) is listed and stored | `internal/settings/schema.go` | done | 2 | |
| Files and Search settings groups (files.*, explorer.*, search.*) are listed and stored | `internal/settings/schema.go` | done | 2 | |
| Workbench and Window settings groups (workbench.*, window.*, keyboard.*) are listed and stored | `internal/settings/schema.go` | done | 2 | |
| Git and Diff Editor settings groups (git.*, scm.*, diff.*, diffEditor.*) are listed and stored | `internal/settings/schema.go` | done | 2 | |
| GitHub Issues and Markdown settings groups (githubIssues.*, markdown.*) are listed and stored | `internal/settings/schema.go` | done | 2 | |

## Session and files on disk

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Restore the open projects of the last session (window.restoreWindows) | `internal/app/app.go` | partial | 5 | The last folder only |
| Restore tabs, splits, cursor, selections, scroll, folds, pinned and preview state | `internal/session` | partial | 5 | No folds |
| Restore side bar, panel, expanded folders, view sizes and hidden views | `internal/session` | partial | 5 | Side bar, expanded folders and Open Editors |
| Restore navigation history, closed tabs and recent files per project | `internal/session` | partial | 5 | Closed tabs and recent files |
| Keep a damaged session file and tell the user | `internal/app/app.go` | done | 2 | |
| Remember window size, position and maximized state per project, on a visible display | `internal/app/windowplace.go` | done | 3 | macOS; Linux keeps size and position only |
| Save, Save All, Save As and Revert File | `internal/workspace/documents.go, filecommands.go` | done | 3 | |
| Atomic writes, with progress and Cancel for large saves | `internal/fsutil, internal/document` | partial | 4 | Atomic; no progress or Cancel |
| Auto save after a delay or on focus change (files.autoSave, files.autoSaveDelay) | `internal/workspace/config.go` | missing | 4 | |
| Trim trailing whitespace and insert final newline on save (files.*) | `internal/workspace/config.go` | done | 3 | |
| Prompt to save, don't save or cancel on close | `internal/workspace/confirm.go` | done | 2 | |
| Hot exit: unsaved and untitled files come back after quit or close (files.hotExit) | `internal/backup, internal/workspace/hotexit.go` | done | 3 | |
| Restored unsaved text warns when the file changed on disk, with Compare; unrestorable text is kept in a folder | `internal/workspace/hotexit.go` | done | 3 | The question comes on save |
| Save conflict prompt: overwrite, compare or cancel; recreate a deleted file | `internal/workspace/saveconflict.go` | partial | 4 | Compare opens the disk version in a read-only editor beside; no diff view |
| Read-only and no-permission files are marked and locked | `internal/workspace/status.go` | partial | 4 | Read-only files are locked and marked in the status bar; the tab has no mark |
| Only UTF-8 text is edited; other files are refused with a message | `internal/document` | done | 3 | Also UTF-8 with BOM and UTF-16 |
| Watch the project and reload open files and views changed on disk | `internal/workspace/watch.go` | done | 3 | |
| Watch open files outside the project and mark deleted files | `internal/workspace/outside.go` | partial | 5 | Files outside the folder are checked twice each second while they show; deleted files are marked |

## Text editing

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Type, delete, undo and redo | `internal/workspace (MyGo editor)` | done | 2 | |
| Cut, copy and paste with the system clipboard | `internal/desktop, internal/keymap` | done | 2 | |
| Move and select by character, word, word part, line, paragraph, page and document | `internal/keymap/vscode` | partial | 4 | No word part or paragraph |
| Delete word, word part, to line start or end, and cut to line end | `internal/keymap/vscode` | partial | 4 | No word part or cut to line end |
| Select all, select line, expand and shrink selection | `internal/keymap/vscode` | partial | 4 | Select all only |
| Multiple cursors: add above and below, at line ends, next and previous match, all matches | `internal/keymap/vscode` | partial | 4 | Above, below and Option+click |
| Undo and redo cursor moves; cancel extra cursors | `internal/keymap/vscode` | partial | 4 | Cancel extra cursors only |
| Insert line above and below, new line with auto indent | `internal/keymap/vscode` | partial | 4 | New line with auto indent only |
| Move, copy, duplicate, delete, join and transpose lines or selections | `internal/keymap/vscode` | missing | 4 | |
| Indent and outdent with Tab and Shift+Tab | `internal/keymap/vscode` | partial | 4 | Tab inserts the indent of the file; no outdent |
| Toggle line and block comments | `internal/keymap/vscode` | missing | 4 | |
| Sort lines (also ignoring case), reverse lines, remove duplicate lines | `internal/app/commands.go` | missing | 4 | |
| Change case: upper, lower, title, snake, kebab, camel, Pascal | `internal/keymap/vscode` | missing | 4 | |
| Trim trailing whitespace command | `internal/keymap/vscode` | missing | 4 | |
| Jump to and select to the matching bracket | `internal/keymap/vscode` | missing | 4 | |
| Auto close brackets and quotes (editor.autoClosingBrackets) | `internal/workspace/config.go` | missing | 4 | |
| Indentation from file and language, or fixed tab size and spaces (editor.detectIndentation, tabSize, insertSpaces) | `internal/workspace/config.go` | partial | 4 | All, but a tab always shows 4 columns wide |
| Change indentation of one file from the status bar | `internal/workspace/fileformat.go` | missing | 4 | |
| Apply .editorconfig: indent, tab width, line ending, trim, final newline, max line length; warn on other charsets | `internal/editorconfig, internal/workspace/editorconfig.go` | partial | 4 | Not tab width of the display, max line length and the charset warning |
| New untitled text files, Save As to name them | `internal/workspace/untitled.go` | done | 3 | |
| Find in file with match case, whole word, regex, find in selection, history | `internal/findwidget` | missing | 4 | |
| Replace one or all in file, with preserve case | `internal/findwidget` | missing | 4 | |
| Find next and previous, and use selection for find | `internal/findwidget` | missing | 4 | |
| Resize the find widget | `internal/findwidget` | missing | 4 | |
| Complete #issue numbers and @users in Markdown, on request too | `internal/workspace/github.go, internal/issueui` | missing | 7 | |

## Editor display

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Editor font family, size, ligatures and line height (editor.*) | `internal/workspace/fontfamily.go` | partial | 4 | Size and line height |
| Line numbers on, relative or off; toggle line numbers command | `internal/workspace/config.go` | partial | 4 | No toggle command |
| Word wrap off, on, at column or bounded, and a per-tab toggle (editor.wordWrap, wordWrapColumn) | `internal/workspace/wordwrap.go` | missing | 4 | |
| Show whitespace: none, selection, trailing, all | `internal/workspace/config.go` | missing | 4 | |
| Rulers and indent guides | `internal/workspace/config.go` | missing | 4 | |
| Highlight the current line and choose the cursor style | `internal/workspace/config.go` | partial | 4 | Always highlights; one cursor style |
| Scroll past the last line, scroll by line, center the cursor | `internal/workspace/config.go, internal/keymap` | missing | 4 | |
| Fold and unfold regions from the gutter and keys: toggle, all, recursive, levels 1-9, selection (editor.folding) | `internal/workspace/config.go, internal/keymap/vscode` | missing | 4 | |
| Color bracket pairs by depth (editor.bracketPairColorization.enabled) | `internal/bracketcolor` | missing | 4 | |
| Show control characters (editor.renderControlCharacters) | `internal/workspace/unicodemarks.go` | missing | 4 | |
| Box invisible, ambiguous and non-ASCII characters, with allow lists by character and locale | `internal/unicodehighlight` | missing | 4 | |
| Tooltip on a marked character says why it is marked, and a show hover command | `internal/workspace/unicodemarks.go` | missing | 4 | |
| Editor context menu: references, peek, symbol, line, Git, GitHub, palette | `internal/workspace/config.go` | partial | 4 | Cut, copy, paste, history, compare, palette |
| Cursor position, indentation, encoding, line ending and language in the status bar | `internal/workspace/status.go` | done | 3 | Shows them; only the position is a button |
| Change line ending from the status bar | `internal/workspace/status.go` | missing | 4 | |
| Large files open in a lighter viewer-editor with edit, undo, find and save, without highlighting | `internal/largefile` | missing | 4 | |
| Large file find, go to line with line counting, and copy size limit | `internal/largefile` | missing | 4 | |
| Open images with zoom, fit, actual size and background choice | `internal/viewer/image.go` | missing | 7 | |
| Play animated GIF and PNG | `internal/viewer/animated.go` | missing | 7 | |
| Play video and audio with seek, volume and loop | `internal/viewer/media.go` | missing | 7 | |
| View PDF files | `internal/viewer/pdf.go` | missing | 7 | |
| Hex view of binary files: go to offset, select, copy hex or text, open as text | `internal/viewer/hex.go` | missing | 7 | |
| Viewer actions: reveal in Finder, open with default app, open in Preview, copy path | `internal/viewer/chrome.go` | missing | 7 | |

## Languages and syntax colors

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Syntax colors for the editor's built-in languages | `internal/syntax (MyGo editor)` | partial | 4 | Go only |
| Own highlighting for JS, TS, TSX, HTML, Svelte, Astro, Go, go.mod, SQL, JSON, Markdown, MDX, Dockerfile | `internal/syntax` | partial | 4 | Go only |
| Own highlighting for functional and systems languages (Elixir, Haskell, OCaml, Clojure, Julia, Nim, Solidity and more) | `internal/syntax` | missing | 4 | |
| Own highlighting for scripts, build and data files (PowerShell, CMake, Starlark, LaTeX, CSV, log, .env, ignore, Git files) | `internal/syntax` | missing | 4 | |
| Detect the language by file name, extension or shebang | `internal/syntax/lookup.go` | partial | 4 | Go files by extension |
| Change Language Mode picker and status bar item | `internal/workspace/fileformat.go` | missing | 4 | |
| Theme colors for syntax in light, dark and high contrast | `internal/design/token/syntax.go` | done | 2 | |

## Code navigation and problems (no language server)

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Go to and peek definition, also open to the side (name based index) | `internal/workspace/definition.go, internal/search/symbols` | missing | 5 | |
| Go to and peek declaration, type definition and implementations | `internal/workspace/symbolnav` | missing | 5 | |
| Go to, peek and find all references; next and previous reference; close peek | `internal/search/references, internal/workspace/symbolnav` | missing | 5 | |
| Cmd+click on a name goes to its definition | `internal/workspace/definition.go` | missing | 5 | |
| Go back, forward and to the last edit location | `internal/workspace/navhistory, nav.go` | missing | 5 | |
| Go to Line/Column with preview of the target | `internal/gotoline, internal/palette` | partial | 4 | No preview |
| Breadcrumbs of the path, with pickers and keyboard focus | `internal/workspace/breadcrumbs.go` | partial | 5 | Folder and file names with pickers; no symbols |
| Problems panel: mismatched brackets, conflict markers, mixed line endings, JSON errors, YAML tab indent in open files | `internal/problems, internal/insights` | missing | 4 | |
| Problems filter, collapse, open, copy message and copy path | `internal/insights/list.go` | missing | 4 | |
| Next and previous problem, in file or across files | `internal/workspace/problemnav.go` | missing | 4 | |
| Problem counts in the status bar and panel badge | `internal/workspace/status.go` | missing | 4 | |
| TODO panel of TODO, FIXME, HACK, XXX, BUG, NOTE, TECHDEBT comments in the project, with status bar count | `internal/todo, internal/insights` | missing | 5 | |

## Explorer

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| File tree with lazy folders and Git status colors | `internal/workspace/filetree` | partial | 5 | No Git colors |
| Hide files by files.exclude and gray out ignored files | `internal/workspace/filetree/ignore.go` | partial | 5 | files.exclude hides files; ignored files are not gray |
| Refresh, collapse all, and Reveal Active File in the tree | `internal/workspace/sidebar.go` | done | 3 | |
| Filter files in the tree | `internal/workspace/filetree/find.go` | done | 3 | |
| Multiple selection and keyboard navigation | `internal/workspace/filetree/view.go` | done | 3 | |
| Open with click (preview), Space, Cmd+Down, or Open to the Side | `internal/workspace/filetree, explorercmds.go` | done | 3 | |
| New file and new folder with inline name entry and checks | `internal/workspace/fileops.go` | done | 3 | |
| Rename inline | `internal/workspace/fileops.go` | done | 3 | |
| Cut, copy and paste files, with progress and Cancel | `internal/workspace/fileops.go` | partial | 5 | No progress or Cancel |
| Drag to move, Alt-drag to copy, drop files from Finder to import | `internal/workspace/filetree/view.go` | partial | 5 | No drop from Finder |
| Move to Trash or delete for good, with confirm (explorer.confirmDelete) and unsaved warning | `internal/workspace/filedelete.go` | done | 3 | |
| Undo and redo file operations | `internal/workspace/fileundo.go` | done | 3 | |
| Copy path and relative path, also of the active file | `internal/workspace/sidebar.go` | done | 3 | |
| Reveal in Finder and open in external Terminal | `internal/workspace/explorermenu.go` | partial | 5 | No external Terminal |
| Find in Folder | `internal/workspace/explorercmds.go` | missing | 5 | |
| Select for compare, compare with selected, compare two selected files | `internal/workspace/explorercmds.go` | missing | 6 | |
| Show local history of a file from the tree | `internal/workspace/explorermenu.go` | done | 3 | |
| Open Editors section with close, Save All and Close All | `internal/workspace/sidebar.go` | partial | 5 | Close; no Save All and Close All buttons |
| Empty, unreadable and missing folder states | `internal/workspace/filetree/view.go` | done | 3 | |

## Tabs and layout

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Tabs with file icon, unsaved dot, Git color, read-only and deleted marks | `internal/workspace/tabbar.go` | partial | 5 | No Git color |
| Tabs with the same name show their folder | `internal/workspace/tablabel` | missing | 5 | |
| Preview tabs, Keep Open (workbench.editor.enablePreview) | `internal/workspace/tabs.go` | done | 3 | |
| Pin and unpin tabs | `internal/workspace/tabs.go` | done | 3 | |
| Close tab, others, to the right, saved, all, group, all editors; middle click closes | `internal/workspace/tabbar.go` | done | 3 | |
| Reopen closed editor | `internal/workspace/tabs.go` | done | 2 | |
| Next, previous, by index 1-9 and last editor in group | `internal/workspace/tabs.go` | done | 2 | |
| Editor switcher and Show All Editors by appearance | `internal/workspace/switcher.go, internal/palette` | partial | 5 | Show All Editors only |
| Drag tabs to reorder, move between groups, split, or copy with Alt | `internal/workspace/editordrop.go` | done | 3 | |
| Drop tree files on editor areas to open or split | `internal/workspace/editordrop.go` | done | 3 | |
| Double click the empty tab bar for a new file | `internal/workspace/tabbar.go` | done | 3 | |
| Split editor left, right, up and down | `internal/layout, internal/workspace/tabmove.go` | done | 3 | |
| Move editor to a group by direction, next, previous, first, last, or within the group | `internal/workspace/tabmove.go` | done | 3 | |
| Focus group by number, next and previous | `internal/app/commands.go` | done | 3 | |
| Resize groups by drag or command, reset and toggle group sizes | `internal/workspace/resize.go` | partial | 5 | Drag and reset; no commands to grow or shrink |
| Maximize the editor group, or also hide side bar and panel | `internal/workspace/maximize.go` | done | 3 | |
| Activity bar with view badges, show or hide views, and a Manage menu | `internal/workspace/activitybar.go` | missing | 5 | |
| Show, hide, resize and focus the side bar | `internal/workspace/toolwindows.go` | done | 2 | |
| Bottom panel: show, hide, maximize, move right or bottom, resize | `internal/workspace/toolwindows.go` | missing | 5 | |
| Error view with Try Again when a file cannot open | `internal/workspace/editorgroup.go` | missing | 5 | |

## Search

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Search Everywhere with All, Actions, Files and Text tabs | `internal/search/finder, internal/search/everywhere` | missing | 5 | |
| Go to File with line suffix and prefixes for commands, symbols, lines and text, and help | `internal/search/finder/quick.go` | missing | 5 | |
| Go to Symbol in editor and in workspace | `internal/search/symbols` | missing | 5 | |
| Recent Files popup with views, and remove from recent | `internal/search/finder/recent.go` | partial | 5 | Files only; no remove |
| Find in Files with match case, whole word, regex | `internal/search/textsearch` | missing | 5 | |
| Scope project or directory, file mask, file type filter, include non-project items | `internal/search/finder` | missing | 5 | |
| Preview of the selected result | `internal/search/finder/preview.go` | missing | 5 | |
| Replace in Files: one, per file or all, with confirm, progress and Cancel | `internal/search/finder/replaceview.go, replace.go` | missing | 5 | |
| Search includes unsaved text of open files | `internal/search/textsearch/overlay.go` | missing | 5 | |
| Skip files by search.exclude, files.exclude and ignore files (search.useIgnoreFiles) | `internal/search/textsearch` | missing | 5 | |
| Smart case (search.smartCase) | `internal/search/textsearch` | missing | 5 | |
| Find window in the panel with result tree, expand, collapse, clear, copy, open to side | `internal/search/finder/findwindow.go` | missing | 5 | |
| Next and previous search result | `internal/workspace/search.go` | missing | 5 | |
| File and symbol index that follows file changes | `internal/search/files, internal/search/symbols` | missing | 5 | |

## Git / source control

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| States for no Git, no repository (Initialize Repository), loading and errors | `internal/gitui/scm.go` | missing | 6 | |
| Clone a repository, also recursive, then open here or in a new window | `internal/gitui/clone.go` | missing | 6 | |
| Source Control view with merge, staged and changed files, as list or tree, with sort | `internal/gitui/scm.go, scmmenu.go` | missing | 6 | |
| Stage and unstage a file, all files, or all merge changes | `internal/gitui/stagerows.go` | missing | 6 | |
| Discard changes of files or all, with confirm; untracked go to Trash (git.discardUntrackedChangesToTrash) | `internal/gitui/discard.go` | missing | 6 | |
| Open changes, open file, open HEAD version, open staged changes, reveal in Finder or tree | `internal/gitui/changemenu.go, openfile.go` | missing | 6 | |
| Click opens diff or file (git.openDiffOnClick), inline Open File action | `internal/gitui/rowopen.go` | missing | 6 | |
| Add file to .gitignore or .git/info/exclude | `internal/gitui/viewcommands.go` | missing | 6 | |
| Commit message box with branch hint and font size (scm.inputFontSize) | `internal/gitui/scmcommit.go` | missing | 6 | |
| Commit staged or all, amend, sign off, skip hooks, empty commit | `internal/gitui/commitflow.go, commitvariants.go` | missing | 6 | |
| Smart commit, save-first prompt and no-verify and empty-commit confirms (git.* settings) | `internal/gitui/commitflow.go` | missing | 6 | |
| Always sign off and commit signing (git.alwaysSignOff, git.enableCommitSigning) | `internal/gitui/commitflow.go` | missing | 6 | |
| Write the commit message in a full editor tab (git.useEditorAsCommitInput) | `internal/workspace/commitmessage.go` | missing | 6 | |
| Commit and push or sync, and post commit command | `internal/gitui/scmcommit.go` | missing | 6 | |
| Undo last commit | `internal/gitui/commitops.go` | missing | 6 | |
| Fetch, fetch prune, fetch all, autofetch (git.autofetch) | `internal/gitui/sync.go` | missing | 6 | |
| Pull, pull with rebase, pull from a remote and branch, pull mode and tag settings | `internal/gitui/sync.go` | missing | 6 | |
| Push, push to, follow tags, push tags, force push with confirm and lease (push settings) | `internal/gitui/pushflow.go` | missing | 6 | |
| Push preview dialog with outgoing commits and files | `internal/gitui/push.go` | missing | 6 | |
| Sync and sync with rebase, publish branch, update project (git.confirmSync and sync settings) | `internal/gitui/sync.go` | missing | 6 | |
| Running Git operations show progress and can be cancelled | `internal/gitui/task.go, internal/git/progress.go` | missing | 6 | |
| Refresh Git status by command | `internal/gitui` | missing | 6 | |
| Status bar branch item and sync button with incoming and outgoing counts | `internal/gitui/statusbar.go` | missing | 6 | |
| Checkout branch, tag, remote branch or revision, also detached, with stash or force on conflicts | `internal/gitui/branches.go` | missing | 6 | |
| Create branch (also from a ref), rename, delete local and remote branches | `internal/gitui/branchactions.go` | missing | 6 | |
| Branch actions menu: compare, diff with working tree, update, push, new worktree | `internal/gitui/branchactions.go` | missing | 6 | |
| Merge and rebase onto a branch, abort merge or rebase | `internal/gitui/refcommands.go` | missing | 6 | |
| Continue, skip and abort a running merge, rebase, cherry-pick or revert | `internal/gitui/scmcommit.go` | missing | 6 | |
| Cherry-pick a commit, abort cherry-pick | `internal/gitui/commitops.go` | missing | 6 | |
| Create and delete local and remote tags | `internal/gitui/tagcommands.go` | missing | 6 | |
| Add, edit, remove remotes; Manage Remotes dialog | `internal/gitui/remotes.go` | missing | 6 | |
| Stash: all, with untracked, staged only, with message and save-first prompt | `internal/gitui/stash.go` | missing | 6 | |
| View, apply, pop, drop and drop all stashes | `internal/gitui/stash.go` | missing | 6 | |
| Shelve changes and unshelve from the Shelf (kept by the editor) | `internal/gitui/shelf.go` | missing | 6 | |
| Worktrees: list, add, delete, open here or in a new window | `internal/gitui/worktrees.go` | missing | 6 | |
| Submodules: list with state and update | `internal/gitui/submodules.go` | missing | 6 | |
| Conflicts dialog: list, accept yours or theirs, resolve simple conflicts | `internal/gitui/conflicts.go` | missing | 6 | |
| Three-way merge tool with result pane, accept or ignore each change, apply non-conflicting | `internal/gitui/merge.go` | missing | 6 | |
| Commit graph in Source Control with incoming and outgoing marks, files and branch filter | `internal/gitui/scmgraph.go` | missing | 6 | |
| Git Log tab with graph, resizable columns and paging (git.logPageSize, git.commitShortHashLength) | `internal/gitui/logview.go, logcolumns.go` | missing | 6 | |
| Log filters by text or hash, branch, user and path | `internal/gitui/logview.go` | missing | 6 | |
| Commit details with changed files, parents, diff, compare with local, revert selected changes | `internal/gitui/logdetails.go` | missing | 6 | |
| Log actions: copy hash, create patch, checkout, reset, revert, reword, drop, undo, push up to here, branch, tag | `internal/gitui/logmenu.go` | missing | 6 | |
| Interactive rebase: reorder, pick, reword, squash, fixup, drop | `internal/gitui/rebase.go` | missing | 6 | |
| History of the current file and of selected lines | `internal/gitui/history.go` | missing | 6 | |
| Annotate file with Git blame, with options and jump to commit | `internal/gitui/blame.go` | missing | 6 | |
| Blame of the current line in the status bar, with toggle and template | `internal/gitui/blamestatus.go` | missing | 6 | |
| Blame of the current line inline in the editor, with toggle and template | `internal/gitui/blamestatus.go` | missing | 6 | |
| Change markers in the gutter with peek: old text, revert, stage, show diff | `internal/gitui/gutter.go, linechange.go` | missing | 6 | |
| Go to and show next and previous change, revert a hunk | `internal/gitui/linechange.go` | missing | 6 | |
| Stage, unstage and revert selected lines | `internal/gitui/editorcommands.go` | missing | 6 | |
| Rollback the current file | `internal/gitui/actions.go` | missing | 6 | |

## Diff view

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Side by side and unified diff, remembered choice (diffEditor.renderSideBySide) | `internal/gitui/diffview.go` | missing | 6 | |
| Syntax colors and word, span or character change highlights | `internal/gitui/diffoptions.go` | missing | 6 | |
| Ignore whitespace modes (diff.ignoreWhitespace) | `internal/git/diffmode` | missing | 6 | |
| Mark moved code blocks (diff.showMoves) | `internal/git/diffmode` | missing | 6 | |
| Collapse unchanged parts and expand them up, down or all | `internal/multidiff/separator.go` | missing | 6 | |
| Wrap lines and line numbers in diffs (diffEditor.wordWrap) | `internal/gitui/diffoptions.go` | missing | 6 | |
| Next and previous change and difference | `internal/gitui/diffnav.go` | missing | 6 | |
| Stage, unstage and revert a block or selection in a diff | `internal/gitui/hunkactions.go` | missing | 6 | |
| Reload diff, stage or unstage the file from the diff toolbar | `internal/gitui/diffview.go` | missing | 6 | |
| Multi file diff with file tree, filter, collapse all, next and previous file | `internal/multidiff` | missing | 6 | |
| Large diffs load on request; binary and LFS files show a notice | `internal/multidiff/render.go, internal/viewer/compare.go` | missing | 6 | |
| Find in a multi file diff | `internal/multidiff/findbar.go` | missing | 6 | |
| Compare with branch, commit views and revision files (read only) | `internal/gitui/compare.go, grouptab.go, revisionfile.go` | missing | 6 | |
| Compare active file with saved or with the clipboard | `internal/workspace/compare.go` | missing | 6 | |
| Compare images and other media side by side | `internal/viewer/compare.go` | missing | 6 | |

## GitHub

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Sign in through the gh CLI, with states for missing gh, not logged in and no remote | `internal/github/auth.go, internal/ghshared` | missing | 7 | |
| GitHub view with pull request and issue sections and badges | `internal/workspace/github.go` | missing | 7 | |
| Pull request lists: waiting for review, assigned, created, all open, local branches, load more | `internal/prui/sideview.go` | missing | 7 | |
| Search pull requests and save, edit and remove queries | `internal/prui/queries.go` | missing | 7 | |
| Pull request of the current branch in the view and status bar | `internal/prui/status.go` | missing | 7 | |
| Create a pull request with template, reviewers, assignees, labels, milestone, draft, auto-merge | `internal/prui/create.go` | missing | 7 | |
| Pull request page with description, timeline, checks and Markdown | `internal/prui/detailview.go` | missing | 7 | |
| Edit title, description and comments, and add reactions | `internal/prui/detail.go` | missing | 7 | |
| Change reviewers, assignees, labels and milestone | `internal/prui/pickers.go` | missing | 7 | |
| Ready for review, draft, close, reopen, revert, update branch | `internal/prui/detail.go` | missing | 7 | |
| Merge, squash or rebase, auto-merge, merge queue, delete branch | `internal/prui/merge.go` | missing | 7 | |
| Checkout a pull request and return to the default branch | `internal/prui/prs.go` | missing | 7 | |
| Changed files of a pull request, viewed marks, changes since review | `internal/prui/review.go` | missing | 7 | |
| Line, file and reply comments, resolve threads, apply suggestions | `internal/prui/diff.go, threads.go` | missing | 7 | |
| Submit or discard a review: comment, approve, request changes | `internal/prui/dialog.go` | missing | 7 | |
| View and rerun workflow runs and job logs | `internal/prui/logs.go` | missing | 7 | |
| GitHub notifications: unread list, mark read or done | `internal/prui/notifications.go` | missing | 7 | |
| Copy links and open on GitHub or github.dev | `internal/prui/links.go` | missing | 7 | |
| Issue lists from queries with grouping, search and load more (githubIssues.queries) | `internal/issueui/side.go` | missing | 7 | |
| Issue page: edit, comment, close and reopen | `internal/issueui/detailview.go` | missing | 7 | |
| Create issue, also from a selection or a TODO | `internal/issueui/create.go` | missing | 7 | |
| Start, continue and stop working on an issue with branch, assignee and commit message (githubIssues.*) | `internal/issueui/working.go` | missing | 7 | |
| Copy and open a GitHub permalink for the selection | `internal/issueui/permalink.go` | missing | 7 | |
| Cached and refreshed GitHub data | `internal/github/cache.go` | missing | 7 | |
| Refresh pull requests and issues; close all pull request editors | `internal/prui, internal/issueui` | missing | 7 | |

## History

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Local history records a version on each save and on outside changes | `internal/history, internal/workspace/history.go` | done | 3 | |
| History view per file with version list and diff to current text | `internal/history/page.go` | partial | 7 | A picker with the versions; a version opens read-only, without a diff |
| Revert to a version, copy its text | `internal/history/ui.go` | done | 3 | |
| Put a label on the current version | `internal/history/ui.go` | missing | 7 | |
| Limits on age, size and versions per file; pause on low disk space | `internal/history/store.go` | partial | 7 | Age, size and versions per file; no check for low disk space |

## Markdown preview

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| Open Preview in a tab or to the side for Markdown and SVG | `internal/workspace/viewers.go` | missing | 7 | |
| Preview follows edits and renders GitHub style Markdown with images | `internal/viewer/markdown.go` | missing | 7 | |
| Open links from the preview | `internal/viewer/markdown.go` | missing | 7 | |
| Preview font size (markdown.preview.fontSize) | `internal/viewer` | missing | 7 | |

## Review / CLI / external commands

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| editor review: review uncommitted, staged, unstaged, last commit or branch changes and wait for the decision | `internal/review/cli.go` | missing | 7 | |
| editor review with a pull request URL | `internal/review/pr.go` | missing | 7 | |
| editor annotate: comment on a Markdown file, with optional approval gate | `internal/review/cli.go` | missing | 7 | |
| editor plan-hook: review a Claude Code plan from a hook | `internal/review/cli.go` | missing | 7 | |
| JSON and hook output formats of the decision | `internal/review/output.go` | missing | 7 | |
| Review tab with diff type switch or rendered source lines | `internal/reviewui/tab.go` | missing | 7 | |
| Line, range, file and global comments with suggested code; edit and delete | `internal/reviewui/notes.go` | missing | 7 | |
| Annotations sidebar | `internal/reviewui/sidebar.go` | missing | 7 | |
| Approve, Approve with Notes, Send Feedback or Close, with warnings for lost notes | `internal/reviewui/tab.go` | missing | 7 | |
| Agent skill that tells agents how to ask for a review | `skills/editor-review` | missing | 7 | |
| editor <path> opens a file or folder from the shell | `internal/app/shell.go, internal/shellcmd` | missing | 8 | |
| Install and uninstall the editor command in ~/.local/bin, kept up to date | `internal/shellcmd` | missing | 8 | |
| Extend PATH from the login shell so tools are found | `internal/app/shellenv.go` | missing | 8 | |

## Updates and packaging

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| macOS app bundle with name, icon and version (there is no auto update) | `mygo.json, resources` | missing | 8 | |
| File type and folder associations in Finder | `mygo.json` | missing | 8 | |
| Separate Editor Dev profile for builds run outside Applications | `profile.go` | missing | 8 | |
| Install to Applications, quitting and reopening the running app | `Taskfile.yml` | missing | 8 | |

## Logs and telemetry

| Feature | Go source | State | Phase | Note |
|---|---|---|---|---|
| editor.log with rotation, and crash.log | `internal/applog` | done | 2 | |
| Open Logs Folder command | `internal/app/logs.go` | partial | 8 | Open Log File only |
| Recover from panics with a notice; reload a failing window once, keeping unsaved text | `internal/app/panic.go, internal/workspace/guard.go` | partial | 4 | crash.log keeps the cause, but the app ends; Blood cannot catch a trap |
| Plain error messages for file, Git, GitHub and network failures | `internal/errtext` | partial | 6 | Files and settings |
| Traces, metrics and logs as OpenTelemetry JSON lines | `internal/telemetry` | missing | 8 | |
| Performance budgets with budget.exceeded records | `internal/telemetry/budget.go` | missing | 8 | |
| Capture goroutine, heap and CPU profiles on SIGUSR1 | `internal/profiling` | missing | 8 | |
