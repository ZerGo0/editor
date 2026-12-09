package diffmode

import (
	"fmt"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/plural"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	whitespaceLabel = "Ignore Whitespace"
	movesToggle     = "Show Moved Code"
	busyLabel       = "Comparing"
	ignoreMode      = git.WhitespaceIgnore
)

func Controls(e *Engine) {
	ignore := ui.NewSignal(false)
	ui.Watch(func() bool { return Session.Whitespace.Get() != git.WhitespaceNone }, func(on, _ bool) { ignore.Set(on) })
	action.ToggleIconButton(icons.Whitespace, whitespaceLabel, ignore, action.IconOptions{ID: "diff-whitespace"}).OnChange(func() {
		mode := git.WhitespaceNone
		if ignore.Peek() {
			mode = ignoreMode
		}
		Session.Whitespace.Set(mode)
	})
	action.ToggleIconButton(icons.MovedCode, movesToggle, Session.ShowMoves, action.IconOptions{ID: "diff-show-moves"})
	if e != nil {
		Status(e)
	}
}

func Status(e *Engine) {
	p := token.Of()
	ui.Show(e.Busy, func() { feedback.Spinner(busyLabel) })
	ui.Show(func() bool { return e.Notice() != "" }, func() {
		token.TextLabel.Apply(ui.Text(e.Notice)).Style(s.TextColor(p.Tone(token.ToneWarning)), s.SingleLine(true), s.Shrink(1), s.MinWidth(0))
	})
}

func ChangeSummary(d *editor.DiffState) string {
	hunks := d.Hunks()
	if i, _ := d.CurrentHunk(); i >= 0 && len(hunks) > 0 {
		return fmt.Sprintf("%d of %d", i+1, len(hunks))
	}
	return plural.Count(len(hunks), "change", "changes")
}
