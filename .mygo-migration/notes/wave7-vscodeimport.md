# Wave 7: internal/keymap/vscodeimport

Done: internal/keymap/vscodeimport. go vet -gcflags=-e clean, go test passes, gofmt clean, go tool mygo vet clean, no TODO(mygo 1.0).

## Exported API changes
- `(*Summary).View(c)` -> `View()` (done by the tool). No other change.
- `Summary.Report` is read ONCE when the view mounts (plain field, not a signal). Set it before `OpenView`; a later change to the field does not show.
  internal/app/keymapimport.go already builds a new Summary per import, so it needs no change beyond the workspace OpenView migration.

## Changes
- `.Wrap()` dropped (ui.Text wraps by default in 1.0); `.Selectable()` kept.
- Open button: `action.Button(...).OnClick(s.OpenKeybindings)`, only built when OpenKeybindings is not nil (as before).
- TestSummaryShowsTheSections: the old test changed `s.Report` after mount and called `tt.Frame()`. Now it mounts one tester for the
  empty report and one for the full report, and checks `tt.Untracked()` is empty.

## Behavior not kept
- None.

## Open
- None.
