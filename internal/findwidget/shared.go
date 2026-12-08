package findwidget

import (
	"encoding/json"
	"math"

	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

type Shared struct {
	MatchCase *ui.Signal[bool]
	WholeWord *ui.Signal[bool]
	Regex     *ui.Signal[bool]
	Width     *ui.Signal[int]
	History   History
	Replaced  History
	Steps     func() []editor.Binding
}

type savedShared struct {
	MatchCase bool    `json:"matchCase,omitempty"`
	WholeWord bool    `json:"wholeWord,omitempty"`
	Regex     bool    `json:"regex,omitempty"`
	Width     int     `json:"width,omitempty"`
	History   History `json:"history,omitzero"`
	Replaced  History `json:"replaceHistory,omitzero"`
}

func NewShared() *Shared {
	return &Shared{MatchCase: ui.NewSignal(false), WholeWord: ui.NewSignal(false), Regex: ui.NewSignal(false), Width: ui.NewSignal(0)}
}

func (sh Shared) MarshalJSON() ([]byte, error) {
	return json.Marshal(savedShared{MatchCase: sh.MatchCase.Peek(), WholeWord: sh.WholeWord.Peek(), Regex: sh.Regex.Peek(),
		Width: sh.Width.Peek(), History: sh.History, Replaced: sh.Replaced})
}

func (sh *Shared) UnmarshalJSON(data []byte) error {
	var saved savedShared
	if err := json.Unmarshal(data, &saved); err != nil {
		return err
	}
	if sh.MatchCase == nil {
		fresh := NewShared()
		sh.MatchCase, sh.WholeWord, sh.Regex, sh.Width = fresh.MatchCase, fresh.WholeWord, fresh.Regex, fresh.Width
	}
	sh.MatchCase.Set(saved.MatchCase)
	sh.WholeWord.Set(saved.WholeWord)
	sh.Regex.Set(saved.Regex)
	sh.Width.Set(saved.Width)
	sh.History, sh.Replaced = saved.History, saved.Replaced
	return nil
}

func options(f *editor.FindBar, sh *Shared) (caseOn, wordOn, regexOn *ui.Signal[bool]) {
	if sh == nil {
		return f.CaseSensitive(), f.WholeWord(), f.Regexp()
	}
	return sh.MatchCase, sh.WholeWord, sh.Regex
}

func (sh *Shared) apply(f *editor.FindBar) {
	if sh == nil {
		return
	}
	for _, pair := range [][2]*ui.Signal[bool]{{sh.MatchCase, f.CaseSensitive()}, {sh.WholeWord, f.WholeWord()}, {sh.Regex, f.Regexp()}} {
		from, to := pair[0], pair[1]
		ui.Watch(func() [2]bool { return [2]bool{from.Get(), to.Get()} }, func(v, _ [2]bool) {
			if v[0] != v[1] {
				to.Set(v[0])
			}
		})
	}
}

func (sh *Shared) remember(query string) {
	if sh != nil {
		sh.History.Add(query)
	}
}

func (sh *Shared) history() *History {
	if sh == nil {
		return nil
	}
	return &sh.History
}

func (sh *Shared) rememberReplacement(text string) {
	if sh != nil {
		sh.Replaced.Add(text)
	}
}

func (sh *Shared) replaceHistory() *History {
	if sh == nil {
		return nil
	}
	return &sh.Replaced
}

func (sh *Shared) inputWidth() float32 {
	if sh == nil || sh.Width.Get() <= 0 {
		return token.FindInputWidth.Px()
	}
	return max(float32(sh.Width.Get()), token.FindInputWidth.Px())
}

func (sh *Shared) resizer(input ui.Element) func(pane.SashResult) {
	var want float32
	return func(r pane.SashResult) {
		switch {
		case r.Reset:
			sh.Width.Set(0)
			return
		case r.Held && r.Delta == 0:
			want = input.LayoutBounds().W
			return
		case r.Delta == 0:
			return
		case !r.Held:
			want = input.LayoutBounds().W
		}
		want = max(whole(want-r.Delta), token.FindInputWidth.Px())
		sh.Width.Set(int(want))
	}
}

func whole(v float32) float32 { return float32(math.Round(float64(v))) }
