# Wave 7: internal/ghshared, internal/ghshared/ghtest

Packages done: internal/ghshared, internal/ghshared/ghtest. `go vet -gcflags=-e` clean, `go test` passes (ghshared: 3 new test files/tests: restore_test.go, widgets_test.go, TestStateViewFollowsThePhase; ghtest has no tests), gofmt clean, `go tool mygo vet <dir>` clean, no `TODO(mygo 1.0)`.

## Exported API changes (old -> new)

### Session (embedded in prui.PRs and issueui.Issues)
- Fields `Phase`, `PhaseErr`, `Closed` are gone: they are signals now, so views follow them.
  - read: `p.Phase` -> `p.Phase()`, `p.PhaseErr` -> `p.PhaseErr()`, `p.Closed` -> `p.Closed()` (tracked `Get`: fine in bindings, memos, Watch, handlers; in a view body wrap in a binding / ui.Show / ui.DynamicOn or it is an untracked read).
  - write: `p.Phase, p.PhaseErr = conn.phase, conn.err` -> `p.SetPhase(conn.phase, conn.err)` (one signal, one write).
  - IMPORTANT ordering in `apply`: call `SetPhase` AFTER the plain fields that views read when the phase changes (`repo`, `local`, `be`, ...) and BEFORE the code that checks `Phase() == PhaseReady` (rebuildCustom/refreshCurrent/loadViewer...). A signal write outside a handler (FakeHost.Pump in tests) runs the effects at once, so a view keyed on the phase sees the fields as they are at that moment. The restored detail view reads `repo()` when the phase changes.
- A Session must come from `NewSession` (a zero Session panics: nil signals). `ConnGen`, `Ctx`, `Host`, `Wording` unchanged.
- `Act(busy *string, ...)` -> `Act(busy *ui.Signal[string], ...)`; `PostComment(busy *string, draft string, ...)` -> `PostComment(busy *ui.Signal[string], draft string, ...)` (draft is read at the call: pass `d.draft.Peek()`). The caller's busy fields (`d.busy`, `f.busy`, `i.working.busy`) become signals.
- `Close`, `Post`, `AuthFailure`, `Fail`, `Connect`, `Latest`, `StateMessage`, `TrackState`, `RestoreDetails` keep their signatures.
- `RestoreDetails`: the restored view now follows the session (ui.DynamicOn on closed/phase/repo match): Loading -> "Loading #N...", not ready -> StateView following the phase, other repo -> DetailLoadFailed, ready -> `show(number)` called ONCE (make what show builds reactive itself). Closing the session clears it.

### Views
- `StateView(m StateMessage, connect) ui.Element` -> `StateView[M StateMessage | func() StateMessage](m M, connect) ui.Element`. Pass a func to follow the phase:
  `ghshared.StateView(func() ghshared.StateMessage { return p.StateMessage(p.repo.Host) }, p.Connect).Style(style.Grow(1))`. A plain StateMessage is shown once.
  Callers: prui/stateview.go:27, issueui/side.go:274, issueui/create.go:106 (gate the ready/not-ready switch with `ui.Show(func() bool { return p.Phase() == ghshared.PhaseReady }, ...)`).
- `CommentBox(draft *string, busy string, post)` -> `CommentBox(draft *ui.Signal[string], busy func() string, post)` (e.g. `ghshared.CommentBox(d.draft, d.busy.Get, ...)`). The button disables itself while the trimmed draft is empty or busy is not "".
- `CreateFooter(busy, blocked string)` -> `CreateFooter(busy, blocked func() string)`. The spinner + "<busy>..." and the blocked text follow the funcs; the Create button disables while either is not "". `blocked` must read the signals the form validation reads.
- `SmallButton(label, disabled bool)` -> `SmallButton(label, disabled func() bool)` (nil = enabled; `false` -> `nil`; `!idle` -> `func() bool { return d.busy.Get() != "" }`).
- `MutedText(text string)` -> `MutedText[V string | func() string](text V)` (pass a func for changing text).
- `MetaText(text string)`, `ErrorNotice`, `GhostButton`, `Options`, `ErrorItem`, `DetailLoading`, `DetailLoadFailed`: only the context argument went (already done by the tool).
- `ToggleSectionWithArrows(c, open *bool)` (polled c.Shortcut) -> `ToggleSectionWithArrows(open *ui.Signal[bool], k ui.KeyEvent) bool`: a key handler. Right (no modifiers) opens a closed section, Left closes an open one; returns whether it took the key. Callers (prui/sideview.go:392, issueui/side.go:289) call it from the list's `OnKey` when the selected row is a section header: `l.OnKey(func(k ui.KeyEvent) bool { r, ok := selectedRow(); return ok && r.kind == rowHeader && ghshared.ToggleSectionWithArrows(r.sec.open, k) })`. Section open state becomes a `*ui.Signal[bool]` (rows memo reads it so the row remakes, see wave4-list notes).

### ghtest
- `NaturalWidth(text, width, height)` -> removed (it duplicated `testutil.NaturalTextWidth`; TextBody is regular weight, same width). Callers: prui/rowfit_test.go:20, issueui/side_fit_test.go:48 -> `testutil.NaturalTextWidth(fitTitle)`.
- `SideTester(actions, view, overlay func())`, `StatusTester(items func())`, `ViewTester(id, overlay func())`, `FakeHost.Views map[string]func()`, `OpenView(id, title, view func())`: already func() (tool).
- `Start` waits for `s.Phase() != PhaseLoading`. `Pump`/`Drain`/`WaitFor` run posted updates directly (not batched as a handler): see the SetPhase ordering note.

## Patterns
- Shared state that several feature views read (phase, closed) as unexported signals with getter methods on the embedded struct; one struct signal (NewSignalFunc with nil equal, since it holds an error) for values written together.
- A view helper that may get a fixed or a changing value: union type param `[M T | func() T]` and a type switch: plain -> build once, func -> `ui.DynamicOn(fn, build)`.

## Behavior not kept
- None found. ToggleSectionWithArrows is now focus-scoped (an OnKey on the list) rather than a window shortcut guarded by "list focused"; same effect.

## Open
- None in scope.
