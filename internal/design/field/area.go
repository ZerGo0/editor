package field

import (
	"math"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	defaultMinLines = 1
	defaultMaxLines = 10
	fontLineRatio   = 1.25
)

type AreaOptions struct {
	Placeholder string
	Error       func() string
	Icon        *ui.SVG
	MinLines    int
	MaxLines    int
	Toggles     []Toggle
	Actions     []Action
	Disabled    func() bool
	ReadOnly    bool
	AutoFocus   bool
	FontSize    float32
	Mono        bool
	ID          string
}

func TextArea(label string, value *ui.Signal[string], o AreaOptions) *ui.TextAreaElement {
	lo, hi := o.MinLines, o.MaxLines
	if lo <= 0 {
		lo = defaultMinLines
	}
	if hi < lo {
		hi = max(lo, defaultMaxLines)
	}
	f := frame{label: label, error: o.Error, leading: o.Icon, toggles: o.Toggles, actions: o.Actions, disabled: o.Disabled}
	var in *ui.TextAreaElement
	f.build(token.Of(), true, func() ui.Element {
		in = ui.TextAreaBase(value).Lines(lo, hi).ReadOnly(o.ReadOnly)
		in.Key(keyOf(o.ID, label))
		dropSwallowed(in, value)
		size := in.Size()
		placeholder := ui.NewMemo(func() string {
			return oneLinePlaceholder(o.Placeholder, size.Get().Width-2*token.PadInputX.Px())
		})
		in.Placeholder(placeholder)
		action.Tooltip(in.Element, func() string {
			if value.Get() == "" && placeholder.Get() != o.Placeholder {
				return o.Placeholder
			}
			return ""
		})
		if o.AutoFocus {
			in.AutoFocus()
		}
		return in.Element
	})
	if o.Mono {
		token.TextMono.Apply(in.Element)
	}
	if o.FontSize > 0 {
		in.Style(s.FontSize(o.FontSize), s.FixedLineHeight(float32(math.Round(float64(o.FontSize*fontLineRatio)))))
	}
	return in
}
