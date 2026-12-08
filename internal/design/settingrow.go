package design

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const settingMenuLabel = "More Actions for "

type SettingOptions struct {
	Category string
	Modified func() bool
	Note     string
	Menu     func(m *ui.Menu)
}

var (
	settingRowShape  = s.Of(s.Width(s.Fill), s.Align(s.Stretch), s.Radius(token.RadiusControl.Px()))
	modifiedBarShape = s.Of(s.Width(token.ModifiedBarWidth.Px()), s.NoShrink(true))
	settingBodyShape = s.Of(s.Grow(1), s.MinWidth(0), s.Gap(token.GapInline.Px()),
		s.Padding(token.GapStack.Px(), token.PadRow.Px(), token.GapStack.Px(), token.PadPanel.Px()-token.ModifiedBarWidth.Px()))
	settingTitleShape = s.Of(s.Width(s.Fill), s.Gap(token.GapRowIcon.Px()), s.Align(s.Center))
	settingClipShape  = s.Of(s.SingleLine(true), s.Shrink(1), s.MinWidth(0))
	settingControl    = s.Of(s.Width(s.Fill), s.Align(s.Center))
	revealGear        = s.Of(s.Opacity(token.OpacityHidden.Value()), s.GroupHover(s.Opacity(token.OpacityFull.Value())),
		s.GroupFocusWithin(s.Opacity(token.OpacityFull.Value())))
)

func SettingRow(title, description string, o SettingOptions, control func()) ui.Element {
	p := token.Of()
	shown := s.Background(p.List.Hover)
	row := ui.Row().Key("setting:"+o.Category+title).Style(settingRowShape, s.Hover(shown), s.FocusWithin(shown)).
		Role(ui.RoleGroup).Label(title).Group()
	ui.Watch(row.FocusWithin, func(within, was bool) {
		if within && !was {
			row.ScrollIntoView(ui.ScrollIntoViewOptions{})
		}
	})
	return row.Children(func() {
		bar := ui.Box().Style(modifiedBarShape)
		if o.Modified != nil {
			bar.Style(s.When(o.Modified, s.Background(p.Accent.Base)))
		}
		ui.Column().Style(settingBodyShape).Children(func() {
			ui.Row().Style(settingTitleShape).Children(func() {
				weight := s.FontWeight(s.Weight(token.TextStrong.Weight()))
				spans := []ui.Span{{Text: title, Style: s.Of(s.TextColor(p.Text.Primary), weight)}}
				if o.Category != "" {
					spans = append([]ui.Span{{Text: o.Category + ": ", Style: s.Of(s.TextColor(p.Text.Secondary), weight)}}, spans...)
				}
				ui.Spans(spans).Style(token.TextStrong.Attr(), settingClipShape)
				if o.Note != "" {
					Text(o.Note, token.TextCaption).Style(settingClipShape)
				}
				Spacer()
				if o.Menu != nil {
					action.MenuIconButton(icons.Settings, settingMenuLabel+title, action.IconOptions{Tooltip: "More Actions..."}, o.Menu).Style(revealGear)
				}
			})
			if description != "" {
				Text(description, token.TextParagraph)
			}
			ui.Row().Style(settingControl).Children(control)
		})
	})
}
