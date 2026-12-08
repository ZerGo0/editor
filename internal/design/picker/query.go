package picker

import (
	"math"

	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const queryID = "picker-query"

type QueryOptions struct {
	Placeholder   string
	Toggles       []field.Toggle
	Actions       []field.Action
	Error         func() string
	Busy          func() bool
	NoAutoFocus   bool
	SelectAll     bool
	Multiline     bool
	TabMovesFocus bool
	OnKeys        func(Keys)
}

type Keys struct {
	Up, Down, PageUp, PageDown bool
	Next, Previous             bool
	Side, Submitted, Changed   bool
	Older, Newer               bool
}

var busyBarShape = s.Of(s.Position(s.Absolute), s.Left(0), s.Right(0), s.Bottom(0))

func Query(label string, query *ui.Signal[string], o QueryOptions) ui.Element {
	var in ui.Element
	if o.Multiline {
		area := field.TextArea(label, query, field.AreaOptions{Placeholder: o.Placeholder, Icon: icons.Search, Toggles: o.Toggles,
			Actions: o.Actions, Error: o.Error, AutoFocus: !o.NoAutoFocus, ID: queryID, MaxLines: token.FindInputMaxLines})
		if o.SelectAll {
			area.SetTextSelection(0, math.MaxInt)
		}
		in = area.Element
		queryKeys(area, in, o)
	} else {
		line := field.TextInput(label, query, field.InputOptions{Placeholder: o.Placeholder, Icon: icons.Search, Toggles: o.Toggles,
			Actions: o.Actions, Error: o.Error, AutoFocus: !o.NoAutoFocus, ID: queryID})
		if o.SelectAll {
			line.SetTextSelection(0, math.MaxInt)
		}
		in = line.Element
		queryKeys(line, in, o)
	}
	if o.Busy != nil {
		ui.Show(o.Busy, func() { feedback.ProgressBar(label).Style(busyBarShape) })
	}
	return in
}
