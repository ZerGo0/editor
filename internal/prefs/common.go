package prefs

import (
	"slices"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/jsonc"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	viewShape     = s.Of(s.Grow(1), s.Width(s.Fill), s.MinHeight(0))
	growShape     = s.Of(s.Grow(1), s.MinWidth(0))
	shrinkShape   = s.Of(s.Shrink(1), s.MinWidth(0))
	iconShape     = s.Of(s.Width(token.IconSize.Px()), s.Height(token.IconSize.Px()), s.NoShrink(true))
	underline     = s.BorderWidth(0, 0, token.BorderWidth.Px(), 0)
	toolbarShape  = s.Of(s.Gap(token.GapControl.Px()), s.Padding(token.GapStack.Px(), token.PadView.Px()), s.Align(s.Center), s.Width(s.Fill), s.NoShrink(true), underline)
	problemsShape = s.Of(s.Gap(token.GapInline.Px()), s.Padding(token.GapStack.Px(), token.PadView.Px()), s.Width(s.Fill), s.NoShrink(true), underline)
)

type viewWidth func() float32

func (w viewWidth) get() float32 {
	if w == nil {
		return 0
	}
	return w()
}

func (w viewWidth) narrow() bool {
	x := w.get()
	return x > 0 && x < token.NarrowViewWidth.Px()
}

type searchFocus struct {
	want *ui.Signal[bool]
	in   *ui.TextInputElement
}

func newSearchFocus() searchFocus {
	return searchFocus{want: ui.NewSignal(false)}
}

func (f *searchFocus) bind(in *ui.TextInputElement) {
	f.in = in
	ui.Watch(f.want.Get, func(on, _ bool) {
		if on {
			f.want.Set(false)
			in.Focus()
		}
	})
}

func (f *searchFocus) focused() bool {
	return f.in != nil && f.in.Focused()
}

func follow[T comparable](read func() T) *ui.Signal[T] {
	var zero T
	sig := ui.NewSignal(zero)
	ui.WatchFunc(read, func(v, _ T) { sig.Set(v) }, nil)
	return sig
}

func toolbar(label string, fn func()) {
	p := token.Of()
	ui.Row().Style(toolbarShape, s.BorderColor(p.Border.Section)).Role(ui.RoleToolbar).Label(label).Children(fn)
}

func openJSONButton(label string, width viewWidth, open func()) {
	ui.DynamicOn(width.narrow, func(narrow bool) {
		if narrow {
			action.IconButton(icons.File, label, action.IconOptions{}).OnClick(open)
			return
		}
		action.Button(label, action.ButtonOptions{Variant: action.Ghost, Icon: icons.File}).OnClick(open)
	})
}

func problems(errs func() []jsonc.Problem, failure func() string) {
	p := token.Of()
	shown := ui.NewMemoFunc(func() []string { return append(problemTexts(errs()), nonEmpty(failure())...) }, slices.Equal[[]string])
	ui.Dynamic(func() {
		texts := shown.Get()
		if len(texts) == 0 {
			return
		}
		ui.Column().Style(problemsShape, s.Background(p.Severity.WarningBackground), s.BorderColor(p.Severity.WarningBorder)).
			Role(ui.RoleAlert).Children(func() {
			for _, e := range texts {
				design.Inline(token.GapRowIcon, func() {
					ui.Icon(feedback.ToneIcon(token.ToneWarning)).Style(iconShape, s.TextColor(p.Severity.Warning))
					design.Text(e, token.TextBody).Style(shrinkShape)
				})
			}
		})
	})
}

func problemTexts(ps []jsonc.Problem) []string {
	out := make([]string, len(ps))
	for i, p := range ps {
		out[i] = p.Text
	}
	return out
}

func nonEmpty(s string) []string {
	if s == "" {
		return nil
	}
	return []string{s}
}
