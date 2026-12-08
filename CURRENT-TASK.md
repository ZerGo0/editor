# Current task: migrate to MyGo 1.0 beta

Status on 2026-12-08: about half done. Work stopped for the day. Nothing is committed.

## Goal

Update the app from `github.com/egoist/mygo v0.10.0` to `v1.0.0-beta.6`, keep the behavior the same, and pass all project checks (`task check`, `task test:e2e`, `task aislop`).

MyGo 1.0 replaces the immediate-mode UI (views ran on every frame) with a retained UI that uses signals (views run one time, like SolidJS). This is a rewrite of all UI code, not a version bump.

## Where the work is

- Branch: `ZerGo0/Dev-2` (renamed from `mygo-1.0`, made from `main` at 51df2d3). All changes are uncommitted in the working tree: 423 files, +16.9k / -11.9k lines.
- `go.mod` is already on `v1.0.0-beta.6`. `go tool mygo migrate-ui -write .` already ran on the whole repo. It left `// TODO(mygo 1.0): ...` comments where a person must decide. Every one of them must be gone at the end.
- Migration notes, kept in the repo for now: `.mygo-migration/`. Delete this folder before the final commit.
  - `.mygo-migration/playbook.md`: the conventions and working rules that every package followed. Read it first.
  - `.mygo-migration/notes/*.md`: one file per migrated package, with exported API changes, patterns, behavior that changed, and open items. Read the notes of a package's dependencies before you migrate it.
  - `.mygo-migration/notes/followups.md`: open items for the later waves (mostly for `workspace`).
  - `.mygo-migration/migrate-todos.txt`: the TODO list that the migration tool printed.
- MyGo 1.0 docs and source: `~/go/pkg/mod/github.com/egoist/mygo@v1.0.0-beta.6/`. Start with `docs/ui/migration.md`, then `docs/ui/views.md`, `data.md`, `styling.md`, `list.md`, `testing.md`.

## Key decisions

- **No context argument:** components take no `c *ui.Context`. Use `ui.Current()` where window services are needed. Capture `c` before a goroutine starts, and set signals from the goroutine with `c.Post`.
- **Theme:** `token.Of()` reads the palette one time, untracked. `design.Root(settings, view)` (it replaces `design.Apply`) makes the window content again when the palette changes. So all workspace state must live in the model, not in signals that a view makes.
- **State:** state that views show is in signals or stores on the model, made in the constructors. Option fields that can change after mount are `func() T`, or signals.
- **Looks:** hover, pressed, focus-visible, disabled and group-hover are style states, not polling.
- **Lists:** `design/list` is built on `ui.List` and `ui.Tree` (virtualized, keyed). See `notes/wave4-list.md`.
- **Design rules:** `TestDesignRules` and `TestNoMotion` (in `internal/design`) are updated for the 1.0 API. The allowlist is empty and only shrinks.
- **Agents:** the user asked that agents use **Sonnet** from now on (model `sonnet`, effort high). Use one agent per package or file group, disjoint files, in dependency order.

## Package status

Done: these packages compile, their tests pass, `mygo vet` is clean and they have no TODOs.

- Base: `token`, `layout`, `telemetry`, `keymap` (its tests compile only when `gitui` compiles), `icons`, `fileicons`, `testutil`, `resources`, search/files, search/textsearch, search/references, `command`, `syntax`.
- Design system: all 17 `internal/design/...` packages, including the root package, `docs/design.md`, gallery, redlines and rules tests.
- Features: `git/diffmode`, `findwidget`, `insights`, `workspace/filetree`, `palette`, `search/everywhere`, `search/finder`, `ghshared`, `ghshared/ghtest`, `viewer`, `history`, `keymap/vscodeimport`, `largefile`, `document`, `prefs`, `issueui`, `multidiff`, `reviewui`, `workspace/symbolnav`.

Partly done:

- `internal/prui`: all non-test code is migrated, and `go build` is clean. Six test files are not migrated: `detail_test.go`, `diff_test.go`, `features_test.go`, `format_test.go`, `notifications_test.go`, `prs_test.go`. See `notes/wave9-prui.md`.
- `internal/gitui` (18.7k lines, split in 3 parts, about 112 TODOs left):
  - Part 1, the core (model, SCM view, persistence, widgets): done, but not tested yet, because the package does not compile. See `notes/wave9-gitui-core.md`.
  - Part 2, diffs/gutter/blame/conflicts/merge/rebase/patch tabs: not started. A plan is in `notes/wave9-gitui-diffs.md`.
  - Part 3, log/branches/remotes/push/sync/stash/shelf/worktrees/submodules/commit flow: not started. A plan is in `notes/wave9-gitui-log.md`.
  - To list all errors: `go build -gcflags=-e ./internal/gitui/ > /tmp/gitui-errors.txt 2>&1`.

Not started:

- `internal/workspace`: 10.4k lines plus 5k test lines, about 120 TODOs. It is planned in 3 parts. Only the planning of part 1 (core) is done, see `notes/wave10-workspace-core.md`.
  - Part 1, core: workspace.go view.go host.go documents.go editorgroup.go editorstate.go tabs.go tabbar.go tabmove.go editordrop.go viewstate.go wordwrap.go sidebar.go activitybar.go toolwindows.go resize.go maximize.go status.go notify.go titlebar.go chrome.go watermark.go keys.go codekeys.go actions.go focus.go surfacefocus.go config.go editorconfig.go fontfamily.go prefsstate.go findstate.go nav.go breadcrumbs.go editormouse.go update.go guard.go env.go
  - Part 2, after part 1: git.go github.go review.go compare.go viewers.go virtual.go peek.go definition.go referencesearch.go problemnav.go insights.go search.go quickopen.go gotoline.go switcher.go openrecent.go history.go unicodemarks.go brackets.go commitmessage.go
  - Part 3, in parallel with part 2: fileops.go filecommands.go filedelete.go explorermenu.go explorercmds.go fileundo.go fileformat.go untitled.go unsaved.go saveconflict.go confirm.go prompt.go outside.go watch.go ignored.go foldersettings.go confignotice.go hotexit.go
  - Important items from `followups.md`:
    - wrap the content in `design.Root`;
    - start `FrameClock.FrameStarted` from `ui.OnFrame`;
    - call `prefs` `Refresh()` on settings changes;
    - make live settings changes reach editors that are already open;
    - make word wrap (Alt+Z) work: a mounted diff does not wrap again after a change, so mount it again;
    - Cmd+F while the find bar is open must focus the query again;
    - `internal/layout` is plain structs, so it needs a revision signal.
- `internal/app` (6 TODOs) and the root `main` package.
- `e2e/`: the harness uses `plugins/automation`, so most tests only need the same labels and roles. `e2e/qa_measure_test.go` calls the removed `design.Apply` and `c.MeasureText`.

## Next steps, in order

1. `gitui` parts 2 and 3, in parallel, with Sonnet agents. Give each agent its file list (above), the playbook and `notes/wave9-gitui-core.md` plus its own plan notes. Then one agent makes the whole `gitui` package pass `go test`.
2. In parallel with step 1: finish the six `prui` test files, then run `go test ./internal/prui/`.
3. `workspace` part 1. It can start before `gitui` compiles, as design work, but it cannot type-check until `gitui` and `prui` compile. Then parts 2 and 3 in parallel. Then one agent makes `go test ./internal/workspace/...` pass.
4. `internal/app` and the root package. Also port the review-window fix (see below).
5. `e2e/`: make it compile, then run `task test:e2e` and fix the failures.
6. Final checks:
   - Run `task check`, `task test:e2e` and `task aislop`.
   - Run `go test ./internal/design -run 'TestDesignRules|TestNoMotion'`.
   - Run `rg 'TODO\(mygo 1.0\)'`; it must print nothing.
   - Check the time budgets in AGENTS.md: unit tests under 8 s, e2e under 60 s.
   - Delete `.mygo-migration/` and this file before you commit.
7. Review the behavior changes listed in the notes (section "Risks" or "behavior not kept" in each file), and decide with the user which ones to fix.

Estimate for the rest: about 3 to 4 hours of agent time, if no large problems come up. The e2e suite is the largest risk, because it is the first test that runs the whole app on 1.0.

## Agent prompt template

Each migration agent got this prompt (`<NAME>` = notes file name, `<DIRS>` = its scope):

> You are migrating part of a Go desktop app from MyGo 0.10 (immediate-mode UI) to MyGo 1.0.0-beta.6 (retained, signal-based UI). First read the playbook: .mygo-migration/playbook.md. It has the repo conventions, where the MyGo docs are, and the working rules. Follow it exactly. Also read every file in .mygo-migration/notes/ (notes from agents who migrated the packages below yours), and the project's docs/design.md before you change UI. Your scope (edit only these directories): <DIRS>. Goal: every package in your scope compiles with all its tests (`go vet -gcflags=-e ./<pkg>/` clean), `go test ./<pkg>/` passes, gofmt is clean, no `TODO(mygo 1.0)` comments remain in scope, and the behavior is the same as before (compare with `git diff` and `git show HEAD:<file>`). Write your notes file .mygo-migration/notes/<NAME>.md as the playbook says. In your final message, give: packages done, test results, exported API changes, open problems.

## Separate bug fixes (not on this branch yet)

The user reported two bugs during this session. An agent handled them in a separate worktree from `main`: `.claude/worktrees/agent-a401c2792c9ea1e31`, branch `worktree-agent-a401c2792c9ea1e31`. The changes are uncommitted. In that worktree, `task check`, `task test:e2e` and `task aislop` passed.

1. **`editor review` / `editor annotate` opened a new window, and the window state seemed lost.** Fixed.
   - Files: `internal/app/review.go` (reuse the open window that holds the repository, file or folder, else the last active window), `internal/app/paths.go` (`lastActiveWhere`), new `internal/app/windowplace.go` (a new project window takes the bounds of the last active window or of the last saved state), `internal/app/app.go`, `internal/review/cli.go` (`GitRoot` exported), and `e2e/` with 4 new tests.
   - Open items: a review of a separate git worktree inside an open project still opens its own window, and a new window opens exactly on top of the last one (no offset).
2. **Word wrap resets:** this is intentional. Alt+Z is a per-file toggle (commit 7c18030) that resets when the file closes, as in VS Code. Nothing was changed.
   - The agent found a small defect and did not fix it: the first Alt+Z in a Git diff tab of a file that has its own toggle has no visible effect.

Not decided yet: commit the fix to `main` now, or apply it to `ZerGo0/Dev-2` in step 4. The patch touches `internal/app`, so expect conflicts with the migration. Get the patch with `git -C .claude/worktrees/agent-a401c2792c9ea1e31 diff`, and also copy the new file `internal/app/windowplace.go`.
