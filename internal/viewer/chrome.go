package viewer

import (
	"path/filepath"
	"strings"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/feedback"
	dpane "github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	infoSeparator = "  \u00b7  "
	toolbarLabel  = "Viewer actions"
)

var (
	viewShape   = style.Of(style.Width(style.Fill), style.Height(style.Fill))
	headerShape = style.Of(style.Padding(0, token.PadRow.Px()), style.Width(style.Fill), style.BorderWidth(0, 0, token.BorderWidth.Px(), 0))
	footerShape = style.Of(style.Height(token.StatusBarHeight.Px()), style.Padding(0, token.PadBarText.Px()), style.NoShrink(true), style.Width(style.Fill),
		style.Align(style.Center), style.BorderWidth(token.BorderWidth.Px(), 0, 0, 0))
	overlayShape = style.Of(style.Position(style.Absolute), style.Top(token.GapControl.Px()), style.Right(token.GapControl.Px()))
)

func (s *State) View() ui.Element {
	p := token.Of()
	return ui.Column().Style(viewShape, style.Background(p.Layer.Editor)).Ref(&s.root).Children(func() {
		s.header()
		s.pane.body()
		s.footer()
	})
}

func (s *State) header() {
	p := token.Of()
	dpane.Toolbar(toolbarLabel, func() {
		s.pane.controls()
		design.Spacer()
		action.IconButton(icons.Reveal, "Reveal in Finder", action.IconOptions{ID: "reveal"}).OnClick(s.reveal)
		action.Button("Open With Default App", action.ButtonOptions{Variant: action.Ghost, Small: true, ID: "open-default"}).OnClick(s.openDefault)
		action.Button("Copy Path", action.ButtonOptions{Variant: action.Ghost, Small: true, ID: "copy-path"}).OnClick(s.copyPath)
	}).Style(headerShape, style.Background(p.Layer.Panel), style.BorderColor(p.Border.Default))
}

func (s *State) footer() {
	p := token.Of()
	ui.Show(func() bool { return s.pane.info() != "" }, func() {
		ui.Row().Style(footerShape, style.Background(p.Layer.Panel), style.BorderColor(p.Border.Default)).Children(func() {
			design.Text(s.pane.info, token.TextCaption).Style(style.SingleLine(true))
		})
	})
}

func (s *State) name() string { return filepath.Base(s.path) }

func joinInfo(parts ...string) string {
	kept := parts[:0:0]
	for _, p := range parts {
		if p != "" {
			kept = append(kept, p)
		}
	}
	return strings.Join(kept, infoSeparator)
}

func message(title, description, actionLabel string, onAction func()) {
	detail.Centered(func() {
		feedback.Empty(feedback.EmptyOptions{Title: title, Message: description, Action: actionLabel, OnAction: onAction})
	})
}

type playKey struct{ playing, focused bool }

func playButton(id string, playing, disabled func() bool, toggle func()) {
	var button ui.Element
	ui.DynamicOn(func() playKey { return playKey{playing: playing(), focused: ui.Untrack(button.Focused)} }, func(k playKey) {
		label, icon := "Play", icons.Play
		if k.playing {
			label, icon = "Pause", icons.Pause
		}
		button = action.IconButton(icon, label, action.IconOptions{ID: id, Disabled: disabled}).OnClick(toggle)
		if k.focused {
			button.AutoFocus()
		}
	})
}

const (
	zoomInKeys  = "\u2318="
	zoomOutKeys = "\u2318-"
)
