package design

import (
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	viewBodyShape = s.Of(s.Width(s.Fill), s.Padding(token.GapStack.Px(), token.PadView.Px()), s.Gap(token.GapStack.Px()))
	pageShape     = s.Of(s.Width(s.Fill), s.Padding(token.PadView.Px()), s.Gap(token.GapSection.Px()))
	formShape     = s.Of(s.Width(s.Fill), s.Gap(token.GapGroup.Px()))
	settingShape  = s.Of(s.Width(s.Fill), s.Gap(token.GapInline.Px()))
	fillShape     = s.Of(s.Width(s.Fill), s.Height(s.Fill))
)

func Text[V string | func() string](v V, style token.TextStyle) ui.Element {
	p := token.Of()
	color := p.Text.Primary
	if style.Muted() {
		color = p.Text.Secondary
	}
	var el ui.Element
	switch text := any(v).(type) {
	case string:
		el = ui.Text(style.Format(text))
	case func() string:
		el = ui.Text(func() string { return style.Format(text()) })
	}
	el.Style(style.Attr(), s.TextColor(color))
	if style == token.TextHeading || style == token.TextTitle {
		el.Role(ui.RoleHeading)
	}
	return el
}

func Stack(gap token.Space, body func()) ui.Element {
	return ui.Column().Style(s.Width(s.Fill), s.Gap(gap.Px())).Children(body)
}

func Inline(gap token.Space, body func()) ui.Element {
	return ui.Row().Style(s.Align(s.Center), s.Gap(gap.Px())).Children(body)
}

func Spacer() ui.Element {
	return ui.Box().Style(s.Grow(1))
}

func ViewBody(body func()) ui.Element {
	return ui.Column().Style(viewBodyShape).Children(body)
}

func Page(title string, body func()) ui.Element {
	scroll := ui.ScrollView().Style(fillShape).Label(title)
	scroll.Children(func() {
		ui.Column().Style(pageShape).Children(func() {
			Text(title, token.TextHeading)
			body()
		})
	})
	return scroll
}

func Form(label string, body func()) ui.Element {
	return ui.Column().Style(formShape).Role(ui.RoleGroup).Label(label).Children(body)
}

func Setting(title, description string, control func()) ui.Element {
	return ui.Column().Style(settingShape).Role(ui.RoleGroup).Label(title).Children(func() {
		Text(title, token.TextStrong)
		if description != "" {
			Text(description, token.TextParagraph)
		}
		control()
	})
}
