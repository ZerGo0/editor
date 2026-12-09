package workspace

import (
	"github.com/ZerGo0/editor/internal/gotoline"
	"github.com/ZerGo0/editor/internal/largefile"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/palette"
)

const countingLinesLabel = "Counting lines..."

func (w *Workspace) goToLargeLine(tab *layout.Tab, large *largefile.State) {
	item := func(query string) palette.Item {
		count, _ := large.Doc.LineCount()
		pos := large.Position()
		t := gotoline.Parse(query, int(count), func(line int) int { return large.LineChars(int64(line)) })
		return palette.Item{Label: t.Label(int(pos.Line), int(pos.Column), int(count)), Value: t, Disabled: !t.LineOK}
	}
	w.palette.Show(palette.Mode{
		Label:       goToLineLabel,
		Placeholder: gotoline.Placeholder,
		Search: func(query string, done func([]palette.Item)) {
			done([]palette.Item{{Label: countingLinesLabel, Disabled: true}})
			large.WhenCounted(func() { done([]palette.Item{item(query)}) })
		},
		Accept: func(it palette.Item) {
			t := it.Value.(gotoline.Target)
			w.focusTab.Set(tab)
			large.GoTo(int64(t.Line), t.CaretColumn())
		},
	})
}
