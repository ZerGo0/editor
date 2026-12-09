package findwidget

import (
	"strings"

	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

type Submit uint8

const (
	NoSubmit Submit = iota
	Enter
	ShiftEnter
	AltEnter
	CmdEnter
)

const lineBreak = "\n"

type FieldOptions struct {
	Error     func() string
	Toggles   []field.Toggle
	Disabled  func() bool
	AutoFocus bool
	History   *History
	OnSubmit  func(Submit)
}

func Field(label string, value *ui.Signal[string], o FieldOptions) *ui.TextAreaElement {
	in := field.TextArea(label, value, field.AreaOptions{Placeholder: label, Error: o.Error, MaxLines: token.FindInputMaxLines,
		Toggles: o.Toggles, Disabled: o.Disabled, AutoFocus: o.AutoFocus})
	in.Style(s.FixedLineHeight(token.FindLineHeight.Px()))
	return in.OnTextKey(func(k ui.TextKey) bool {
		if k.Key == ui.KeyUp || k.Key == ui.KeyDown {
			return browse(in, o.History, k)
		}
		if k.Key != ui.KeyEnter {
			return false
		}
		if k.Mods == ui.Ctrl {
			start, end := in.TextSelection()
			in.ReplaceText(start, end, lineBreak)
			return true
		}
		submit := submitOf(k.Mods)
		if submit == NoSubmit {
			return false
		}
		if o.OnSubmit != nil {
			o.OnSubmit(submit)
		}
		return true
	})
}

func submitOf(mods ui.Modifiers) Submit {
	switch mods {
	case 0:
		return Enter
	case ui.Shift:
		return ShiftEnter
	case ui.Alt:
		return AltEnter
	case ui.Cmd:
		return CmdEnter
	}
	return NoSubmit
}

func browse(in *ui.TextAreaElement, h *History, k ui.TextKey) bool {
	if h == nil || k.Mods != 0 {
		return false
	}
	text := k.Text()
	runes := []rune(text)
	start, end := in.TextSelection()
	step, edge := h.Next, !strings.Contains(string(runes[min(end, len(runes)):]), lineBreak)
	if k.Key == ui.KeyUp {
		step, edge = h.Prev, !strings.Contains(string(runes[:min(start, len(runes))]), lineBreak)
	}
	if !edge {
		return false
	}
	next, ok := step(text)
	if ok {
		k.SetText(next)
	}
	return ok
}
