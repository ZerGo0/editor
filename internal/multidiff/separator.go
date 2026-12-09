package multidiff

import (
	"fmt"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

var (
	separatorPad   = s.Padding(token.GapInline.Px())
	separatorShape = s.Of(s.Grow(1), s.AlignSelf(s.Stretch), s.Align(s.Center), s.Gap(token.GapInline.Px()),
		s.Padding(0, token.PadRow.Px()), s.Radius(token.RadiusControl.Px()))
	separatorText = s.Of(token.TextMono.Attr(), s.SingleLine(true), s.Shrink(1), s.MinWidth(0))
)

func separator(sep ui.Element, sp *editor.DiffSeparator) {
	p := token.Of()
	c := ui.Current()
	sep.Style(separatorPad)
	sep.Children(func() {
		ui.Row().Style(separatorShape, s.Background(p.Layer.Panel)).Children(func() {
			if sp.Lines == 0 {
				ui.Text(sp.Header).Style(separatorText, s.TextColor(p.Text.Secondary))
				return
			}
			expand := func(fn func()) func() {
				return func() {
					if c.Modifiers()&ui.Shift != 0 {
						fn = sp.ExpandAll
					}
					fn()
				}
			}
			chevron := func(icon *ui.SVG, label string, fn func()) {
				action.IconButton(icon, label, action.IconOptions{ID: label}).TabStop(false).OnClick(expand(fn))
			}
			switch {
			case sp.First:
				chevron(icons.ChevronUp, "Expand Up", sp.ExpandUp)
			case sp.Last:
				chevron(icons.ChevronDown, "Expand Down", sp.ExpandDown)
			case sp.Lines <= sp.Step:
				chevron(icons.ExpandAll, "Expand All", sp.ExpandAll)
			default:
				chevron(icons.ChevronDown, "Expand Down", sp.ExpandDown)
				chevron(icons.ChevronUp, "Expand Up", sp.ExpandUp)
			}
			action.Button(fmt.Sprintf("%d Lines", sp.Lines), action.ButtonOptions{Variant: action.Ghost, Small: true, ID: "expand-all-lines"}).
				Label(fmt.Sprintf("Expand %d Unmodified Lines", sp.Lines)).TabStop(false).OnClick(sp.ExpandAll)
		})
	})
}
