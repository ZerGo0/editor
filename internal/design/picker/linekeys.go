package picker

import (
	"strings"
	"unicode/utf8"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
)

const lineBreak = "\n"

type editable[T any] interface {
	TextSelection() (start, end int)
	ReplaceText(start, end int, s string) T
	OnTextKey(fn func(ui.TextKey) bool) T
	OnChange(fn func()) T
}

func queryKeys[T editable[T]](in T, el ui.Element, o QueryOptions) {
	send := func(k Keys) {
		if o.OnKeys != nil {
			o.OnKeys(k)
		}
	}
	in.OnTextKey(func(k ui.TextKey) bool {
		if o.Multiline && k.Key == ui.KeyEnter && k.Mods == ui.Ctrl {
			start, end := in.TextSelection()
			in.ReplaceText(start, end, lineBreak)
			return true
		}
		up, down := true, true
		if o.Multiline {
			up, down = edges(in, el, k.Text())
		}
		got, ok := keysOf(k, up, down, !o.TabMovesFocus)
		if ok {
			send(got)
		}
		return ok
	})
	in.OnChange(func() { send(Keys{Changed: true}) })
}

func edges[T editable[T]](in T, el ui.Element, text string) (up, down bool) {
	start, end := in.TextSelection()
	lines := strings.Contains(text, lineBreak) || el.Bounds().H > token.ControlHeight.Px()
	return !lines || start <= 0, !lines || end >= utf8.RuneCountInString(text)
}

func keysOf(k ui.TextKey, up, down, tabs bool) (Keys, bool) {
	var got Keys
	switch {
	case k.Key == ui.KeyEnter && k.Mods == 0:
		got.Submitted = true
	case k.Key == ui.KeyEnter && k.Mods == ui.Cmd:
		got.Side = true
	case k.Key == ui.KeyUp && k.Mods == 0 && up:
		got.Up = true
	case k.Key == ui.KeyDown && k.Mods == 0 && down:
		got.Down = true
	case k.Key == ui.KeyUp && k.Mods == ui.Alt:
		got.Older = true
	case k.Key == ui.KeyDown && k.Mods == ui.Alt:
		got.Newer = true
	case k.Key == ui.KeyPageUp && k.Mods == 0:
		got.PageUp = true
	case k.Key == ui.KeyPageDown && k.Mods == 0:
		got.PageDown = true
	case k.Key == ui.KeyTab && k.Mods == 0 && tabs:
		got.Next = true
	case k.Key == ui.KeyTab && k.Mods == ui.Shift && tabs:
		got.Previous = true
	default:
		return Keys{}, false
	}
	return got, true
}
