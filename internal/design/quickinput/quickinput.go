package quickinput

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/focus"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	none         = -1
	defaultEmpty = "No matching results"
)

type Action struct {
	Icon  *ui.SVG
	Label string
}

type Item struct {
	Label       string
	Matches     []int
	Description string
	Icon        *ui.SVG
	Leading     func()
	Keys        string
	Group       string
	Action      *Action
}

type State struct {
	Query    *ui.Signal[string]
	Selected *ui.Signal[int]
	list     *ui.ListElement[entry, int]
}

type Options struct {
	Placeholder string
	Busy        func() bool
	Empty       func() string
	WindowKeys  focus.Keys

	OnAccept func(i int, alt bool)
	OnAction func(i int)
	OnClose  func()
}

type entry struct {
	index      int
	item       Item
	groupStart bool
}

type placement struct {
	frame
	below bool
}

var (
	backdropShape = s.Of(s.Position(s.Absolute), s.Left(0), s.Top(0), s.Right(0), s.Bottom(0), s.Align(s.Center))
	panelShape    = s.Of(s.Padding(token.PadPopover.Px()), s.Gap(token.PadPopover.Px()), s.Radius(token.RadiusPopover.Px()),
		s.BorderWidth(token.BorderWidth.Px()), s.ZIndex(token.LayerQuickInput.Z()))
	centeredShape = s.Of(s.Margin(token.TitleBarHeight.Px()+token.OffsetQuickOpen.Px(), 0, 0, 0), s.Width(token.QuickInputWidth.Px()))
	resultsShape  = s.Of(s.Width(s.Fill), s.MaxHeight(token.RowHeight.Px()*token.QuickInputRows), s.Shrink(1), s.Background(s.Transparent))
	rowShape      = s.Of(s.Height(token.RowHeight.Px()), s.Width(s.Fill), s.Padding(0, token.PadRow.Px()), s.Gap(token.GapRowIcon.Px()),
		s.Align(s.Center), s.Radius(token.RadiusControl.Px()))
	groupStartShape  = s.Of(s.BorderWidth(token.BorderWidth.Px(), 0, 0, 0))
	iconShape        = s.Of(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()), s.NoShrink(true))
	fitLabelShape    = s.Of(s.SingleLine(true), s.Shrink(1), s.MinWidth(0))
	cappedLabelShape = s.Of(s.SingleLine(true), s.NoShrink(true), s.MaxWidth(token.QuickInputWidth.Px()/2))
	descriptionShape = s.Of(s.SingleLine(true), s.Grow(1), s.Shrink(1), s.MinWidth(0))
	groupShape       = s.Of(s.SingleLine(true), s.NoShrink(true))
	emptyShape       = s.Of(s.Padding(token.PadInputY.Px(), token.PadRow.Px()))
	hiddenAction     = s.Of(s.Invisible(true), s.Collapse(true))
	shownAction      = s.Of(s.Invisible(false), s.Collapse(false))
)

func NewState() *State {
	return &State{Query: ui.NewSignal(""), Selected: ui.NewSignal(0)}
}

func View(label string, st *State, items func() []Item, o Options) {
	p := token.Of()
	closeView := func() {
		if o.OnClose != nil {
			o.OnClose()
		}
	}
	accept := func(i int, alt bool) {
		if o.OnAccept != nil {
			o.OnAccept(i, alt)
		}
	}
	rows := ui.NewMemoFunc(func() []entry { return entries(items()) }, nil)
	ui.Watch(func() int { return clamp(st.Selected.Get(), len(rows.Get())) }, func(i, _ int) { st.Selected.Set(i) })
	ui.Overlay(func() {
		back := ui.Column().Style(backdropShape).Modal()
		o.WindowKeys.Watch(back)
		at := ui.NewSignal(placement{})
		win := back.Size()
		ui.Watch(win.Get, func(size ui.Size, _ ui.Size) {
			f, below := anchored(chrome.CommandCenterBounds(), ui.Rect{W: size.Width, H: size.Height})
			at.Set(placement{frame: f, below: below})
		})
		back.Children(func() {
			o.WindowKeys.Run()
			panel := ui.Column().Style(panelShape, s.Background(p.Layer.QuickInput), s.BorderColor(p.Border.Widget), s.Dynamic(func() s.Attr {
				pl := at.Get()
				if !pl.below {
					return centeredShape
				}
				return s.Of(s.Position(s.Absolute), s.Left(pl.x), s.Top(pl.y), s.Width(pl.w))
			})).Role(ui.RoleDialog).Label(label)
			token.ElevationDialog.Apply(panel, p)
			panel.OnPressOutside(closeView)
			panel.Children(func() {
				in := field.TextInput(label, st.Query, field.InputOptions{Placeholder: o.Placeholder, AutoFocus: true})
				in.OnTextKey(func(k ui.TextKey) bool {
					n := len(rows.Peek())
					switch {
					case k.Mods == 0 && k.Key == ui.KeyDown:
						st.Move(1, n)
					case k.Mods == 0 && k.Key == ui.KeyUp:
						st.Move(-1, n)
					case k.Key != ui.KeyEnter || st.Selected.Peek() == none:
						return false
					case k.Mods == ui.Super:
						accept(st.Selected.Peek(), true)
					case k.Mods == 0:
						accept(st.Selected.Peek(), false)
					default:
						return false
					}
					return true
				})
				in.OnChange(func() { st.Selected.Set(0) })
				if o.Busy != nil {
					ui.Show(o.Busy, func() { feedback.ProgressBar(label) })
				}
				results(p, st, rows, o, accept)
			})
		})
		back.OverlayShortcut(0, ui.KeyEscape, closeView)
	})
	ui.Watch(ui.Current().WindowActive().Get, func(active, _ bool) {
		if !active {
			closeView()
		}
	})
}

func results(p *token.Palette, st *State, rows *ui.Memo[[]entry], o Options, accept func(i int, alt bool)) {
	l := ui.List(rows, func(e entry) int { return e.index }, func(e entry, r ui.ListRow) {
		resultRow(p, e, r, o, accept)
	}).Select(st.Selected).RowLabel(func(e entry) string { return e.item.Label }).
		RowHeight(token.RowHeight.Px()).SelectionColor(s.Transparent).KeepFocus()
	l.Style(resultsShape)
	l.Children(func() {
		token.TextBody.Apply(ui.Text(func() string {
			if o.Empty != nil {
				if empty := o.Empty(); empty != "" {
					return empty
				}
			}
			return defaultEmpty
		})).Style(emptyShape, s.TextColor(p.Text.Secondary))
	})
	st.list = l
	ui.OnCleanup(func() {
		if st.list == l {
			st.list = nil
		}
	})
}

func resultRow(p *token.Palette, e entry, r ui.ListRow, o Options, accept func(i int, alt bool)) {
	it, i := e.item, e.index
	pick := func(idle, selected s.Color) func() s.Color {
		return func() s.Color {
			if r.Selected() {
				return selected
			}
			return idle
		}
	}
	text, secondary := pick(p.Text.Primary, p.List.PickSelectionText), pick(p.Text.Secondary, p.List.PickSelectionText)
	idleLook, selectedLook := s.Of(s.Hover(s.Background(p.List.Hover))), s.Of(s.Background(p.List.PickSelection))
	row := ui.Row().Style(rowShape, s.Dynamic(func() s.Attr {
		if r.Selected() {
			return selectedLook
		}
		return idleLook
	})).Group()
	if e.groupStart && i > 0 {
		row.Style(groupStartShape, s.BorderColor(p.Border.Default))
	}
	row.Children(func() {
		switch {
		case it.Leading != nil:
			it.Leading()
		case it.Icon != nil:
			ui.Icon(it.Icon).Style(iconShape, s.TextColor(text)).AccessHidden(true)
		}
		label := token.TextBody.Apply(ui.Spans(func() []ui.Span {
			if r.Selected() {
				return list.Spans(it.Label, it.Matches, p.List.PickSelectionText, p.List.PickHighlight)
			}
			return list.Spans(it.Label, it.Matches, p.Text.Primary, p.List.Highlight)
		}))
		if it.Description == "" {
			label.Style(fitLabelShape)
		} else {
			label.Style(cappedLabelShape)
		}
		token.TextLabel.Apply(ui.Text(it.Description)).Style(descriptionShape, s.TextColor(secondary))
		if e.groupStart {
			token.TextLabel.Apply(ui.Text(it.Group)).Style(groupShape, s.TextColor(secondary))
		}
		if it.Keys != "" {
			badge.Keys(it.Keys)
		}
		if it.Action != nil {
			ui.Row().Style(hiddenAction, s.GroupHover(shownAction), s.GroupFocusWithin(shownAction), s.When(r.Selected, shownAction)).Children(func() {
				action.IconButton(it.Action.Icon, it.Action.Label, action.IconOptions{ID: it.Action.Label + ":" + it.Label}).OnClick(func() {
					if o.OnAction != nil {
						o.OnAction(i)
					}
				})
			})
		}
	})
	el := r.Element().OnClick(func() { accept(i, false) })
	if it.Keys != "" {
		el.Description(it.Keys)
	}
}

func entries(items []Item) []entry {
	out := make([]entry, len(items))
	for i, it := range items {
		out[i] = entry{index: i, item: it, groupStart: it.Group != "" && (i == 0 || items[i-1].Group != it.Group)}
	}
	return out
}

func clamp(i, n int) int {
	switch {
	case n == 0:
		return none
	case i < 0:
		return 0
	case i >= n:
		return n - 1
	}
	return i
}
