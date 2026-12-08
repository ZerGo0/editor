# Wave 11: gitui log, refs, remotes, dialogs

Scope: logview, logcolumns, logdetails, logmenu, history, branches, branchactions, branchmodel, refcommands, tagcommands, remotes, remotecommands, remotepicker, push, pushflow, sync, clone, stash, shelf, worktrees, worktreecommands, submodules, namedialogs, commitflow, commitops, commitvariants, viewcommands, rowopen, restore, changemenu, and the tests commitflow, refcommands, remoteflow, logfit, stack.

Status: every file in scope compiles (`go build -gcflags=-e ./internal/gitui/` prints no error for them), gofmt is clean, no `TODO(mygo 1.0)` is left in scope. The in-scope tests compile (`go test -gcflags=-e -c`). No test ran: the package does not build as a whole while the diffs group files are open (rebase, merge, linechange, compare, conflicts, grouptab, gutter, patchtab). Log panel, branch picker, push dialog and persist tests are unverified at runtime.

## Core edits (additive)

- gitui.go: field `columns *ui.Signal[logWidths]` (set in `newGit`). `initViews` builds branches, picker, push, shelf, worktrees, submodules, remotes states before `g.log = newLogState(g, "")`.
- overlay.go: helper `closeWhenUnavailable(open)`. The Overlay call list is unchanged.
- liststate.go: `hasSelection()` (tracked).
- persist.go: log filter, splits and columns go through the new signals (`g.log.edit.set/peek`, `g.log.applied`, `g.log.split`, `g.log.details.split`, `g.columns`).
- Core test lines changed because of my types: commands_test.go, views_test.go, persist_test.go, pure_test.go (signal Get/Peek/Set only).

## New state

- `logState`: `split`, `selected` (OID), `edit logFields`, `applied`, `data` (`logData{commits, rows}`), `lanesWidth` memo, `loading`, `done`, `err`, `focusList`, `listWidth`, `list`. `logEntry` is the row item.
- `commitDetails`: `data`, `selected` (path), `split`.
- `branchesState`, `quickPickState`, `pushState`, `remotesState`, `shelfState`, `worktreeState`, `submoduleState`: fields are signals; list dialogs embed `listState`.
- Dialog bodies rebuild on each open (`modal`). Pickers use `quickinput.View` with a session counter key.

## API changes other files must follow

- `commitInfo(cm, contains func() []string, focus func(string))`. grouptab.go calls it with `nil, nil`.
- `g.log.focusList` is `*ui.Signal[bool]`. compare.go must call `g.log.focusList.Set(true)`.
- `g.log.graph` and `g.log.commits` are now `g.log.data.Peek().rows` and `.commits`.
- `g.log.filter`, `applied`, `split`, `details.split` are signals. Edit filter through `edit.value()`, `edit.peek()`, `edit.set()`.
- `g.columns` replaces `g.layout.Columns` at runtime. `g.layout.Columns` is only the persisted copy.
- `columnHeader()` takes no arguments.
- Test helper `setSnapshot(g, func(*snapshot))` in remoteflow_test.go replaces direct `g.snap` writes.
- `selectedWorktree` is removed (no callers).

## Behavior notes

- `quickPickPopup` is migrated but still not wired in Overlay, as at 51df2d3. The fetch, pull and publish remote pickers still show nothing.
- Push file list has a `loaded` flag. An empty commit no longer shows a skeleton forever (old quirk).
- Log list: Enter uses `OnActivate`. Selection key is the OID, so a reload keeps the selection.
- `branchActions` memo is tracked, so it reads `g.busy.Get()`. Other handlers read `g.busy.Peek()`.
- Column drag does not remount rows (`fit` zeroes the slack).

## Open problems

- Runtime behavior is unverified until the package builds.
- Test lines owned by other groups still fail to compile (persist_test `tab.layout`, diffmodes, diffnav, diffscroll, editorgit tests).
