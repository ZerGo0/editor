package chrome

import (
	"sync"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

var (
	commandCenterShape = s.Of(s.Height(token.ControlHeightSmall.Px()), s.Grow(1), s.MinWidth(token.CommandCenterMinWidth.Px()),
		s.MaxWidth(token.CommandCenterWidth.Px()), s.Radius(token.RadiusPopover.Px()), s.Padding(0, token.PadControlX.Px()), s.Gap(token.GapRowIcon.Px()),
		s.Align(s.Center), s.Justify(s.Center), s.BorderWidth(token.BorderWidth.Px()))
	commandCenterTextShape = s.Of(token.TextLabel.Attr(), s.SingleLine(true), s.MinWidth(0), s.Shrink(1))
	menuAnchorShape        = s.Of(s.Position(s.Absolute), s.Left(0), s.Right(0), s.Bottom(0), s.Height(0))
)

var commandCenter = struct {
	sync.Mutex
	byWindow map[ui.Element]ui.Element
}{byWindow: map[ui.Element]ui.Element{}}

func CommandCenterBounds() ui.Rect {
	root := ui.Current().Root()
	commandCenter.Lock()
	b := commandCenter.byWindow[root]
	commandCenter.Unlock()
	return b.Bounds()
}

func CommandCenter(text, command string, pathMenu func(m *ui.Menu)) ui.Element {
	c := ui.Current()
	p := token.Of()
	info, _ := action.Lookup(command)
	hover := s.Background(p.Bar.CommandCenterHover)
	b := ui.ButtonBase().Key("command-center:"+command).Style(commandCenterShape, s.BorderColor(p.Bar.CommandCenterBorder),
		s.Background(p.Bar.CommandCenter), s.Hover(hover), s.Pressed(hover)).Label(info.Title).KeepFocus()
	track(c.Root(), b)
	action.Tooltip(b, func() string {
		info, _ := action.Lookup(command)
		return action.Hint(info.Title, info.Keys)
	})
	open := ui.NewSignal(false)
	b.Children(func() {
		ui.Icon(icons.Search).Style(smallIconShape, s.TextColor(p.Text.Secondary))
		ui.Text(text).Style(commandCenterTextShape, s.TextColor(p.Text.Secondary))
		if pathMenu != nil {
			action.PopoverMenu(menuAnchor("path-anchor"), pathMenu, ui.PopoverMenuButtonOptions{Open: open})
		}
	})
	if pathMenu != nil {
		b.ContextMenu(pathMenu)
	}
	b.OnClick(func() {
		if pathMenu != nil && c.Modifiers()&ui.Cmd != 0 {
			open.Set(true)
		} else {
			action.Run(command)
		}
	})
	return b
}

func track(root, b ui.Element) {
	commandCenter.Lock()
	commandCenter.byWindow[root] = b
	commandCenter.Unlock()
	ui.OnCleanup(func() {
		commandCenter.Lock()
		if commandCenter.byWindow[root] == b {
			delete(commandCenter.byWindow, root)
		}
		commandCenter.Unlock()
	})
}

func menuAnchor(key string) ui.Element {
	return ui.Box().Key(key).Style(menuAnchorShape).AccessHidden(true).TabStop(false)
}
