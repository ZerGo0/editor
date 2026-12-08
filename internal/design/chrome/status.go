package chrome

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	statusShape     = s.Of(s.Height(s.Fill), s.Padding(0, token.PadStatusItemX.Px()), s.Gap(token.GapInline.Px()), s.Align(s.Center), s.NoShrink(true))
	statusIconShape = s.Of(s.Width(token.IconSizeSmall.Px()), s.Height(token.IconSizeSmall.Px()))
	statusMenuAbove = ui.Placement{Side: ui.SideTop}
)

type StatusOptions struct {
	Icon    *ui.SVG
	Busy    bool
	Label   string
	Tooltip string
	Tone    token.Tone
	Command string
	Menu    func(m *ui.Menu)
	ID      string
	OnClick func()
}

type StatusPart struct {
	Icon *ui.SVG
	Busy bool
	Text string
	Tone token.Tone
}

func StatusItem(text string, o StatusOptions) ui.Element {
	label := o.Label
	if label == "" {
		label = text
	}
	return StatusParts(label, []StatusPart{{Icon: o.Icon, Busy: o.Busy, Text: text, Tone: o.Tone}}, o)
}

func (o StatusOptions) acts() bool {
	return o.Menu != nil || o.OnClick != nil || o.Command != ""
}

func StatusParts(label string, parts []StatusPart, o StatusOptions) ui.Element {
	p := token.Of()
	tip, keys := o.Tooltip, ""
	if o.Command != "" {
		info, _ := action.Lookup(o.Command)
		keys = info.Keys
		if tip == "" {
			tip = info.Title
		}
	}
	if label == "" {
		label = tip
	}
	key := o.ID
	if key == "" {
		key = label
	}
	var b ui.Element
	if o.acts() {
		hover := s.Background(p.Bar.StatusHover)
		b = ui.ButtonBase().Key("status:"+key).Style(s.Hover(hover), s.Pressed(hover)).FocusRingOffset(-token.FocusRingWidth.Px())
		if o.Command != "" {
			b.Disabled(func() bool {
				info, _ := action.Lookup(o.Command)
				return info.Disabled
			})
		}
	} else {
		b = ui.Row().Key("status:" + key).Role(ui.RoleStatus)
	}
	b.Style(statusShape).Label(label)
	if tip != "" {
		action.Tooltip(b, action.Hint(tip, keys))
	}
	b.Children(func() {
		for _, part := range parts {
			color := p.Bar.StatusText
			if part.Tone != token.ToneNeutral {
				color = p.Tone(part.Tone)
			}
			switch {
			case part.Busy:
				ui.Spinner().Style(statusIconShape, s.TextColor(color)).AccessHidden(true)
			case part.Icon != nil:
				ui.Icon(part.Icon).Style(statusIconShape, s.TextColor(color)).AccessHidden(true)
			}
			if part.Text != "" {
				token.TextLabel.ApplyLine(ui.Text(part.Text)).Style(s.TextColor(p.Bar.StatusText), s.SingleLine(true)).AccessHidden(true)
			}
		}
	})
	switch {
	case o.Menu != nil:
		action.PopoverMenu(b, o.Menu, ui.PopoverMenuButtonOptions{Placement: statusMenuAbove})
	case o.OnClick != nil:
		b.OnClick(o.OnClick)
	case o.Command != "":
		b.OnClick(func() { action.Run(o.Command) })
	}
	return b
}
