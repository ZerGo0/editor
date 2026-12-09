package diffmode

import (
	"fmt"
	"time"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui/editor"
)

const (
	selectionFlash = 1500 * time.Millisecond
	scrollAnchor   = 3.0
)

func (e *Engine) moveRow(k moveKey) {
	moves := e.moves.Peek()
	if k.index >= len(moves) {
		return
	}
	m := moves[k.index]
	label := e.moveLabel(m, k.side)
	down := m.NewStart > m.OldStart
	if k.side == editor.DiffNew {
		down = m.OldStart > m.NewStart
	}
	icon := icons.ChevronUp
	if down {
		icon = icons.ChevronDown
	}
	action.Button(label, action.ButtonOptions{Variant: action.Ghost, Small: true, Icon: icon, ID: fmt.Sprintf("move-%d-%d", k.index, k.side)}).
		Style(s.Width(s.Fill), s.Justify(s.Start)).OnClick(func() { e.Jump(k.index, k.side) })
}

func (e *Engine) Jump(index int, from editor.DiffSide) {
	moves := e.moves.Peek()
	if index < 0 || index >= len(moves) {
		return
	}
	m, d := moves[index], e.State
	side, start, end := editor.DiffNew, m.NewStart, m.NewEnd
	if from == editor.DiffNew {
		side, start, end = editor.DiffOld, m.OldStart, m.OldEnd
	}
	d.SetScrollY(max(d.LineTop(side, start)-d.ViewportHeight()/scrollAnchor, 0))
	flash := editor.DiffLineRange{Side: side, Start: start, End: end - 1}
	d.SetSelectedLines(flash, true)
	e.after(selectionFlash, func() {
		if cur, ok := d.SelectedLines(); ok && cur == flash {
			d.SetSelectedLines(editor.DiffLineRange{}, false)
		}
	})
}
