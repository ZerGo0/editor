package list

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type Item struct {
	Label         string
	Matches       []int
	Description   string
	Aside         string
	Icon          *ui.SVG
	Leading       func()
	Git           token.GitStatus
	Count         int
	Strike        bool
	Muted         bool
	Strong        bool
	Spans         []ui.Span
	Rich          func(s Style) []ui.Span
	Depth         int
	Branch        bool
	Open          bool
	Pills         []Pill
	LeadingWidth  float32
	TrailingWidth float32
	Trailing      func()
	Content       func()
	Tone          token.Tone
	Tooltip       string
	Actions       func()
	Menu          func(m *ui.Menu)
	OnClick       func()
	OnDoubleClick func()
	OnAuxClick    func()
	Drop          func(row ui.Element) func() bool
}

const (
	middleButton          = 2
	twistieClosed float32 = 0
)

type Style struct {
	Text      s.Color
	Secondary s.Color
	Highlight s.Color
}

type State struct {
	Row     ui.ListRow
	Focused func() bool
	Width   func() float32
	Depth   int
	Branch  bool
	Open    bool
	Guides  bool
	shown   func() bool
	tree    *ui.TreeRow
	flat    bool
}

var (
	rowShape         = s.Of(s.Height(token.RowHeight.Px()), s.Width(s.Fill), s.Align(s.Center), s.Padding(0, token.PadRow.Px()))
	inlineShape      = s.Of(s.Gap(token.GapInline.Px()), s.Align(s.Center), s.NoShrink(true))
	pillsShape       = s.Of(inlineShape, s.Margin(0, 0, 0, token.GapInline.Px()))
	actionsShown     = s.Of(s.Invisible(false), s.Collapse(false))
	actionsShape     = s.Of(s.Gap(token.GapTight.Px()), s.Align(s.Center), s.NoShrink(true), s.Invisible(true), s.Collapse(true), s.GroupHover(actionsShown))
	indentShape      = s.Of(s.NoShrink(true))
	twistieShape     = s.Of(s.Width(token.TwistieWidth.Px()), s.Height(token.RowHeight.Px()), s.Align(s.Center), s.Justify(s.Center), s.NoShrink(true))
	iconBox          = s.Of(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()))
	iconGap          = s.Margin(0, token.GapRowIcon.Px(), 0, 0)
	iconShape        = s.Of(iconBox, s.NoShrink(true), iconGap)
	leadingShape     = s.Of(s.NoShrink(true), s.Align(s.Center), iconGap)
	contentShape     = s.Of(s.Grow(1), s.MinWidth(0), s.Height(s.Fill), s.Align(s.Center))
	labelShape       = s.Of(s.Grow(1), s.MinWidth(0), s.Gap(token.GapRowIcon.Px()), s.Align(s.Baseline))
	nameShape        = s.Of(token.TextBody.Attr(), s.SingleLine(true), s.Shrink(1), s.MinWidth(0))
	strongShape      = s.FontWeight(s.Weight(token.WeightSemibold))
	descriptionShape = s.Of(token.TextLabel.Attr(), s.SingleLine(true), s.Shrink(descriptionShrink), s.MinWidth(0))
	asideShape       = s.Of(token.TextLabel.Attr(), s.SingleLine(true), s.Shrink(1), s.MinWidth(0), s.MaxWidth(s.Percent(token.AsideMaxPercent)), s.Margin(0, 0, 0, token.GapControl.Px()))
)

type rowLooks struct {
	idle, selected, active, drop s.Attr
}

func looks(p *token.Palette) rowLooks {
	return rowLooks{
		idle:     s.Hover(s.Background(p.List.Hover), Outline(p.List.HoverOutline)),
		selected: s.Of(s.Background(p.List.InactiveSelection), Outline(p.List.SelectionOutline)),
		active:   s.Of(s.Background(p.List.ActiveSelection), s.BorderWidth(token.BorderWidth.Px()), s.BorderColor(p.List.FocusOutline)),
		drop:     s.Background(p.List.Drop),
	}
}

func (st State) inList() bool { return st.Row != (ui.ListRow{}) }

func (st State) indented() bool { return st.tree != nil || st.flat }

func (st State) selected() bool { return st.inList() && st.Row.Selected() }

func (st State) active() bool { return st.selected() && st.Focused != nil && st.Focused() }

func (st State) open() bool {
	if st.tree != nil {
		return st.tree.Expanded()
	}
	return st.Open
}

func Row(st State, it Item) ui.Element {
	p := token.Of()
	row := ui.Row().Style(rowShape).Group()
	host := row
	if st.inList() {
		host = st.Row.Element()
	}
	dropping := func() bool { return false }
	if it.Drop != nil {
		dropping = it.Drop(host)
	}
	look := looks(p)
	row.Style(s.Dynamic(func() s.Attr {
		switch {
		case dropping():
			return look.drop
		case st.active():
			return look.active
		case st.selected():
			return look.selected
		}
		return look.idle
	}))
	showDescription := func() bool { return st.showDescription(it) }
	fit := func() pillFit { return st.fitPills(it, showDescription()) }
	if it.Tooltip != "" {
		action.Tooltip(row, func() string { return tooltip(it, showDescription(), fit()) })
	}
	if st.indented() && st.Guides && st.Depth > 0 {
		guides(row, st.Depth, p.List.IndentGuide, st.shown)
	}
	row.Children(func() {
		if st.indented() {
			twistie(p, st)
		}
		leading(p, it, st.active)
		label(p, it, st.active, showDescription)
		if len(it.Pills) > 0 {
			ui.DynamicOn(fit, func(f pillFit) { pills(f.shown(it.Pills)) })
		}
		aside(p, it, st.active)
		if it.Trailing != nil {
			ui.Row().Style(inlineShape).Children(it.Trailing)
		}
		if it.Actions != nil {
			ui.Row().Style(actionsShape, s.When(st.active, actionsShown)).Children(it.Actions)
		}
		switch {
		case it.Count > 0 && it.Tone != token.ToneNeutral:
			toneCount(p, it, st.active)
		case it.Count > 0:
			badge.Count(it.Count, badge.CountOptions{})
		}
		if it.Git != token.GitNone {
			badge.Decoration(it.Git).AccessHidden(true)
		}
	})
	if it.Menu != nil {
		host.ContextMenu(it.Menu)
	}
	clicks(host, it)
	return row
}

func Outline(color s.Color) s.Attr {
	if color.A == 0 {
		return s.Attr{}
	}
	return s.Of(s.BorderWidth(token.BorderWidth.Px()), s.BorderColor(color))
}

func tooltip(it Item, showDescription bool, fit pillFit) string {
	tip := it.Tooltip
	if it.Description != "" && !showDescription {
		tip += "\n" + it.Description
	}
	if dropped := fit.dropped(it.Pills); len(dropped) > 0 {
		tip += "\n" + droppedNames(dropped)
	}
	return tip
}

func pills(shown []pillTag) {
	if len(shown) == 0 {
		return
	}
	ui.Row().Style(pillsShape).Children(func() {
		for _, t := range shown {
			badge.Tag(t.text, t.opts)
		}
	})
}

func clicks(el ui.Element, it Item) {
	if it.OnClick == nil && it.OnDoubleClick == nil && it.OnAuxClick == nil {
		return
	}
	count, aux := 0, false
	el.OnPointer(func(ev ui.PointerEvent) {
		switch {
		case ev.Kind == ui.PointerPress && ev.Button == 0:
			count = ev.Clicks
		case ev.Kind == ui.PointerPress && ev.Button == middleButton:
			aux = true
		case ev.Kind == ui.PointerRelease && ev.Button == middleButton:
			b := el.Bounds()
			if aux && it.OnAuxClick != nil && ev.X >= 0 && ev.Y >= 0 && ev.X < b.W && ev.Y < b.H {
				it.OnAuxClick()
			}
			aux = false
		case ev.Kind == ui.PointerCancel:
			aux = false
		}
	})
	if it.OnClick == nil && it.OnDoubleClick == nil {
		return
	}
	el.OnClick(func() {
		if count > 1 && it.OnDoubleClick != nil {
			it.OnDoubleClick()
			return
		}
		if it.OnClick != nil {
			it.OnClick()
		}
	})
}

func twistie(p *token.Palette, st State) {
	ui.Box().Style(indentShape, s.Width(float32(st.Depth)*token.IndentStep.Px()))
	arrow := ui.Box()
	if st.tree != nil {
		arrow = st.tree.Arrow()
	}
	arrow.Style(twistieShape)
	if !st.Branch {
		return
	}
	arrow.Children(func() {
		ui.Icon(icons.ChevronRight).Style(iconBox, s.TextColor(p.Icon), s.Rotate(func() float32 {
			if st.open() {
				return token.TwistieOpenAngle
			}
			return twistieClosed
		}))
	})
}

func leading(p *token.Palette, it Item, active func() bool) {
	switch {
	case it.Leading != nil:
		ui.Row().Style(leadingShape).Children(it.Leading)
	case it.Icon != nil && p.IsSkeleton():
		icons.Placeholder(token.IconSize.Px()).Style(iconGap)
	case it.Icon != nil:
		ui.Icon(it.Icon).Style(iconShape, s.TextColor(func() s.Color {
			if active() {
				return p.List.ActiveSelectionText
			}
			return p.Icon
		}))
	}
}

func label(p *token.Palette, it Item, active, showDescription func() bool) {
	if it.Content != nil {
		ui.Row().Style(contentShape).Children(it.Content)
		return
	}
	idle := Style{Text: p.Text.Primary, Secondary: p.Text.Secondary, Highlight: p.List.Highlight}
	switch {
	case it.Tone != token.ToneNeutral:
		idle.Text = p.Tone(it.Tone)
	case it.Muted:
		idle.Text = p.Git.Ignored
	case it.Git != token.GitNone:
		idle.Text = p.GitColor(it.Git)
	}
	chosen := Style{Text: p.List.ActiveSelectionText, Secondary: p.List.ActiveSelectionSecondary, Highlight: p.List.FocusHighlight}
	colors := func() Style {
		if active() {
			return chosen
		}
		return idle
	}
	ui.Row().Style(labelShape).Children(func() {
		name := ui.Spans(func() []ui.Span {
			if it.Spans != nil {
				return it.Spans
			}
			c := colors()
			var spans []ui.Span
			if it.Rich != nil {
				spans = it.Rich(c)
			}
			if spans == nil {
				spans = Spans(it.Label, it.Matches, c.Text, c.Highlight)
			}
			return spans
		}).Style(nameShape)
		if it.Strong {
			name.Style(strongShape)
		}
		if it.Strike {
			name.Style(s.Strikethrough(true))
		}
		if it.Description != "" {
			ui.Text(it.Description).Style(descriptionShape, s.TextColor(func() s.Color { return colors().Secondary })).
				Hidden(func() bool { return !showDescription() })
		}
	})
}

func aside(p *token.Palette, it Item, active func() bool) {
	if it.Aside == "" {
		return
	}
	ui.Text(it.Aside).Style(asideShape, s.TextColor(SecondaryColor(p, active)))
}

func SecondaryColor(p *token.Palette, active func() bool) func() s.Color {
	return func() s.Color {
		if active() {
			return p.List.ActiveSelectionSecondary
		}
		return p.Text.Secondary
	}
}

func guides(row ui.Element, depth int, color s.Color, shown func() bool) {
	on := shown == nil
	row.Draw(func(pt *ui.Painter, r ui.Rect) {
		if !on {
			return
		}
		for i := range depth {
			x := r.X + token.PadRow.Px() + float32(i)*token.IndentStep.Px() + token.TwistieWidth.Px()/2
			pt.Fill(ui.Rect{X: x, Y: r.Y, W: token.IndentGuideWidth.Px(), H: r.H}, color, 0)
		}
	})
	if shown == nil {
		return
	}
	ui.Effect(func() {
		on = shown()
		row.Repaint()
	})
}
