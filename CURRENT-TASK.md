# Current task: migrate to MyGo 1.0 beta

Status on 2026-12-08, end of day. Branch `ZerGo0/Dev-2`. Commits 3ebbedd..771be5d hold the first half of the migration. All work after that is uncommitted in the working tree (213 tracked files changed, plus new files). Nothing is pushed. No agent is running.

## State

- Every package is on `github.com/egoist/mygo v1.0.0-beta.6`. No `TODO(mygo 1.0)` is left.
- `task check` passes (last run at the end of the day).
- The e2e suite (`go test -tags e2e -count=1 ./e2e/...`) passes in about 22 s.
- The stress suite (`task test:perf`) has 5 flags left. Main (51df2d3) had 16 flags, and the branch had 37 right after the migration. So `task test:e2e` still fails, because it now runs `test:perf` too.
- The review-window fix from the bug worktree is on this branch: internal/app/review.go, paths.go, windowplace.go, internal/review/cli.go, and 4 e2e tests. The worktree `.claude/worktrees/agent-a401c2792c9ea1e31` (branch `worktree-agent-a401c2792c9ea1e31`) is no longer needed. Remove it with `git worktree remove` after the user agrees.

## User decisions (keep them)

- Use Sonnet agents (model `sonnet`, effort high), one area per agent, disjoint files.
- `task test:e2e` must always run `task test:perf` (done in Taskfile.yml; AGENTS.md gives a 70 s budget).
- Fix every stress flag properly, also the ones that main already had. Do not change budgets. Do not hide work from the measurement.
- The review-window fix goes on this branch, not on main.

## Next steps, in order

1. **Search in the 1 GB file** (CPU 260 ms per run vs 20 ms, disk read 325 MB vs 64 KiB, p95 532 ms vs 50 ms). The design and the open questions are in `.mygo-migration/notes/wave15-perf-bigsearch.md`.
   - The plan: bounded `FindWithin(..., limit)` in internal/largefile/find.go that scans about 8 MiB; the find bar shows a near match at once, then continues in throttled, cancellable background slices with a "Searching... N%" status.
   - Open question for the user: how much CPU the background continuation may use per Enter, because it counts against the 20 ms budget.
2. **Word wrap latency**: the 200k-line file has a median of 69 ms and a p95 of 194 ms; the 100k-line file with 160-character lines has a median of 656 ms. The budget is 50 ms; the baseline measured 31 and 34 ms. See `.mygo-migration/notes/wave15-perf-wrap.md`.
   - 200k: probably a caret-blink frame inside the quiet window. Try restarting the blink on Alt+Z, and confirm with `MYGO_FRAME_STATS=all`.
   - 100k with 160 characters: the cause is in MyGo. `ui/editor/mount.go:240` `Place` calls `measureWraps` with a fixed 4 ms budget each frame, so wrapping takes about 36 frames. The app has no API to change this. A draft upstream issue is in the notes; measure again before you file it.
3. **Untracked signal read** logged at internal/gitui/gitui.go:199. Likely caller: `Workspace.ViewState` (internal/workspace/viewstate.go:23) calls `w.git.Ready()` outside a binding. A possible fix is `Git.Ready()` reading `g.phase.Peek()`. Confirm first with a temporary `ui.NewTester` check of `tt.Untracked()`, and also look for other untracked reads. See `.mygo-migration/notes/untracked-ready.md`.
4. Run `task check`, `task test:e2e` (includes perf; it must be fully green) and `task aislop`. Fix the aislop findings that the change introduces.
5. Review the points below with the user.
6. Delete `.mygo-migration/`, this file and the baseline copy in the scratchpad. Then commit (only when the user asks; use the commit-message-for-diff skill; split into sensible commits).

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
