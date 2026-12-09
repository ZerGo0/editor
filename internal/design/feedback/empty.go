package feedback

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type EmptyOptions struct {
	Icon     *ui.SVG
	Title    string
	Message  string
	Code     string
	Action   string
	OnAction func()
	Link     string
	OnLink   func()
}

var (
	emptyShape   = s.Of(s.Width(s.Fill), s.Padding(token.PadEmpty.Px(), token.PadView.Px()), s.Gap(token.GapStack.Px()), s.Align(s.Center))
	emptyContent = s.Of(s.MaxWidth(token.EmptyStateWidth.Px()), s.Width(s.Fill), s.Gap(token.GapStack.Px()), s.Align(s.Center))
	emptyIcon    = s.Of(s.Width(token.IconSizeLarge.Px()), s.Height(token.IconSizeLarge.Px()))
	emptyCode    = s.Of(token.TextMono.Attr(), s.Radius(token.RadiusControl.Px()), s.Padding(token.PadInputY.Px(), token.PadInputX.Px()))
	emptyAction  = s.Margin(token.GapInline.Px(), 0, 0, 0)
)

func Empty(o EmptyOptions) ui.Element {
	p := token.Of()
	return ui.Column().Style(emptyShape).Children(func() {
		ui.Column().Style(emptyContent).Children(func() {
			if o.Icon != nil {
				ui.Icon(o.Icon).Style(emptyIcon, s.TextColor(p.Text.Secondary)).AccessHidden(true)
			}
			if o.Title != "" {
				ui.Text(o.Title).Style(token.TextStrong.Attr(), s.TextColor(p.Text.Primary), s.TextAlign(s.Center)).Role(ui.RoleHeading).Level(2)
			}
			if o.Message != "" {
				ui.Text(o.Message).Style(token.TextParagraph.Attr(), s.TextColor(p.Text.Secondary), s.TextAlign(s.Center))
			}
			if o.Code != "" {
				ui.Text(o.Code).Style(emptyCode, s.TextColor(p.Text.Primary), s.Background(p.Layer.Input)).Selectable()
			}
			if o.Action != "" && o.OnAction != nil {
				action.Button(o.Action, action.ButtonOptions{Variant: action.Primary}).Style(emptyAction).OnClick(o.OnAction)
			}
			if o.Link != "" && o.OnLink != nil {
				action.Button(o.Link, action.ButtonOptions{Variant: action.Ghost, Small: true}).OnClick(o.OnLink)
			}
		})
	})
}

func Error(title string, err error, retry func()) ui.Element {
	message := ""
	if err != nil {
		message = err.Error()
	}
	o := EmptyOptions{Title: title, Message: message}
	if retry != nil {
		o.Action, o.OnAction = "Retry", retry
	}
	return Empty(o).Role(ui.RoleAlert).Label(title)
}
