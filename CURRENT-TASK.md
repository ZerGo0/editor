# Current task: migrate to MyGo 1.0 beta

Status on 2026-12-09. Branch `ZerGo0/Dev-2`. All work after 771be5d and the two split commits is uncommitted. Nothing is pushed.

## State

- Every package is on `github.com/egoist/mygo v1.0.0-beta.8`. No `TODO(mygo 1.0)` is left.
- Before the bug fixes: `task check` passed; `task test:e2e` passed except the one MyGo wrap flag; `task aislop` passed except ai-cleanup on .mygo-migration notes (deleted before the commit).
- The review-window fix is on this branch; its worktree is removed.

## User decisions (keep them)

- Use Sonnet agents (model `sonnet`, effort high), one area per agent, disjoint files.
- `task test:e2e` must always run `task test:perf` (done in Taskfile.yml; AGENTS.md gives a 70 s budget).
- Fix every stress flag properly, also the ones that main already had. Do not hide work from the measurement. Budgets change only with user approval, from measured runs.
- Hunt agents use Haiku; the e2e app must never show anything on the real screen.
- The review-window fix goes on this branch, not on main.

## Done on 2026-12-09

- MyGo beta.8. Untracked Git-ready read fixed (viewstate, revision.go) and the editor-title "Open Changes" button made reactive (gitui/editortitle.go, e2e TestOpenChangesButtonFollowsTheGitStatus).
- 1 GB search: parallel chunk scan (largefile/findscan.go); budgets of "search in the 1 GB file" and the 50 MB CPU set from measured runs (user approved "parallel + rebudget").
- 200k wrap: caret blink restarts on Alt+Z (workspace/wordwrap.go).
- Tab switch: blame cache per path, one git process less per new tab, none on revisit (gitui/blamestatus.go).
- 1 GB open: 16 KiB cache blocks (largefile/source.go).
- 100k x 160 wrap: MyGo wraps in 4 ms steps, one per frame. The user takes this as intended (no upstream issue), so its latency budget is now 670 ms, from measured p95 values of 606 ms on an idle machine.
- SlopO: 54 clusters consolidated or ignored with reasons; the stale bug worktree was removed (user approved).
- Headless e2e build: internal/desktop owns every OS call (dialogs, pickers, URLs, Finder, Trash, clipboard of app commands, recent documents); the e2e build sets desktop.SetHeadless and draws menus in the window. Guard test: internal/desktop TestOnlyDesktopCallsTheOS. The widget clipboard of the hidden app still uses the system clipboard (a MyGo gap; the user decided not to file an issue).

## Bug hunt (user request)

10 Haiku agents used the hidden app through mygo-automation. 5 Sonnet agents fixed the confirmed bugs; each fix has a test that fails without it. Fixed after review:
- GitHub "Check Again" reconnects Issues too (`Workspace.connectGitHub`).
- The command palette ran the old first row when Enter came before the results of the typed text (`finder` `deferredAccept`). This was the flaky `TestOverflowAndEdgeCases` changes-diff step.
- The large-file status position reads only the line index; "Col ?" past 64 KiB from the line start. Before this, a 50 MB single-line file indexed the whole file at each status update.
- Not bugs: Tab Size draft (commits on Enter or blur), Cmd/Ctrl+Home/End (keymap table).
- State: `task check` and `task test:e2e` pass; perf has the 100k wrap flag (MyGo) and noise flags that change from run to run (the HEAD baseline has them too). `task aislop`: only the ai-cleanup finding in .mygo-migration notes.

## Second bug hunt

10 more Haiku hunt agents, then 6 Sonnet fix agents. Each fix has a test that fails without it. Fixed:
- Typing w, r, f and other chord endings in dialogs (`workspace/codekeys.go`).
- Search Everywhere: Enter before results; trailing ":" in Files; the All tab screen-reader count includes the "Show N more" rows (`picker.Row.Hidden`).
- Go to Line column clamps to the end of the line.
- Large files: undo after save, position after save while indexing, Find buttons off with no match. Saving keeps the old base file open (TECHDEBT in `largefile/save.go`).
- Source control: graph labels after a branch delete, blame after the text changes, merge skeleton signal writes, "Open File (HEAD)" off for a new file, Cmd+S in the Working Tree diff saves the file (`OpenViewWith` edits path).
- Workspace: rename relabels tab, breadcrumb and editor; Open Editors dot after restore; signal write with one file in two groups.
- GitHub and Settings: Refresh reconnects when the remote changes; Notice moves its action below text that does not fit; settings placeholder and drafts.
- Not changed: shared query between palette and Quick Open, current file not in recents (by design); a shrunk Pull Requests pane (the list scrolls; overlay scroll bar); find `$2_$1` and the toast key (MyGo behavior, taken as intended).
- Tag create and delete refresh the graph labels too.
- State: `task check` and `task test:e2e` pass; `task aislop` only flags the .mygo-migration notes.

## Points to review with the user

- **Very large files:** the line index is now built on demand. The gutter shows "?" for lines that are not indexed yet, and the scroll bar works by bytes until the whole file is indexed.
- `e2e/qa/focus.go`: `focusColumnSlack` was raised from 2 to 3 px, because the MyGo 1.0 splitter reports wider bounds. This makes a QA check looser; decide whether to keep it.
- **Frame telemetry:** MyGo 1.0 has no per-frame build hook. `FrameStarted` now runs from input, so frame-time metrics cover only frames after an input. The e2e harness parser was updated for the 1.0 frame log line.
- **Caret blink:** in 1.0 every caret blink is a counted frame. The Source Control and Graph scenarios now declare `IdleFrames: blinkFramesPerSec`, as other scenarios with a focused text field already did.
- **Leak check:** the scenario now opens 51 tabs (50 measured plus 1 for the warm-up run). Before, the last close found no tab; main had this error too.
- **Escape in the editor:** it now keeps the focus (`keepEscapeFocus`), but only when no workspace key binding acts on Escape, so toasts still hide on Escape.
- **textsearch:** reads file content into a string without a copy (unsafe, with a SAFETY comment). Every match clones what it keeps.
- **Search Everywhere (All):** no progress bar while only the text scan runs.
- **Markdown:** issue and PR descriptions use a new theme on the 4 px grid (`detail.MarkdownTheme`).
- **Undo grouping:** MyGo 1.0 groups typing within 300 ms into one undo step; one e2e test was adjusted for this.
- **Notes:** the other behavior differences are in `.mygo-migration/notes/*.md` (sections "Risks", "behavior" or "open").

## Useful commands

- One stress scenario: `cd e2e && EDITOR_E2E_PERF=1 go test -tags e2e -count=1 -v -run 'TestInputLatencyBudget/scenarios/<name-with-dashes>' ./`
- Baseline of main for comparison: `git archive 51df2d3 | tar -x -C <dir>`, then run the same command in `<dir>` (`./e2e/`). The copy from today is in the session scratchpad and may be gone.
- Outputs from today (scratchpad, may be gone): perf-base.txt (main), perf5.txt (last branch run).

## Reference

- Playbook for agents: `.mygo-migration/playbook.md` (repo conventions for the 1.0 API; agent rules).
- Notes per package and wave: `.mygo-migration/notes/` (waves 1 to 15, followups.md, untracked-ready.md).
- MyGo docs and source: `~/go/pkg/mod/github.com/egoist/mygo@v1.0.0-beta.6/` (docs/ui/migration.md, performance.md).
