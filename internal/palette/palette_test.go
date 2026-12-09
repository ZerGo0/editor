package palette

import (
	"slices"
	"testing"

	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

const (
	testViewW = 800
	testViewH = 600
)

func items(labels ...string) []Item {
	out := make([]Item, len(labels))
	for i, l := range labels {
		out[i] = Item{ID: l, Label: l}
	}
	return out
}

func TestLateResultsOfOldQueryAreDropped(t *testing.T) {
	var pending []func([]Item)
	p := New()
	p.Show(Mode{Label: "Files", Search: func(_ string, done func([]Item)) { pending = append(pending, done) }})
	p.state.Query.Set("ab")
	p.refresh()
	pending[0](items("old"))
	pending[1](items("new"))
	if got := p.items.Peek(); len(got) != 1 || got[0].Label != "new" {
		t.Fatalf("items = %v", got)
	}
}

func TestShowListMovesAndRenders(t *testing.T) {
	var accepted string
	p := New()
	p.Show(Mode{Label: "Open Editors", Search: Static(items("one", "two")), Accept: func(it Item) { accepted = it.ID }})
	tt := ui.NewTester(p.View, testViewW, testViewH)
	if !tt.HasText("one") || !tt.HasText("two") {
		t.Fatal("the items are not shown")
	}
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads: %v", u)
	}
	p.Move(1)
	p.Accept()
	if accepted != "two" || p.IsOpen() {
		t.Fatalf("accepted %q, open %v", accepted, p.IsOpen())
	}
}

func TestTypingSearchesAgainAndShowReplacesTheMode(t *testing.T) {
	var searches int
	p := New()
	p.Show(Mode{Label: "Open Editors", Search: func(query string, done func([]Item)) {
		searches++
		done(Filter(items("one", "two"), query))
	}})
	tt := ui.NewTester(p.View, testViewW, testViewH)
	tt.Type("tw")
	tt.Frame()
	if tt.HasText("one") || !tt.HasText("two") || p.Query() != "tw" {
		t.Fatalf("after typing: query %q, items %v", p.Query(), p.items.Peek())
	}
	if searches != 2 {
		t.Fatalf("searched %d times, want 2 (on open and for the typed text)", searches)
	}
	p.Show(Mode{Label: "Go to Line", Search: Static(items("three"))})
	tt.Frame()
	if _, ok := tt.AccessByRole(ui.RoleDialog, "Go to Line"); !ok || !tt.HasText("three") || p.Query() != "" {
		t.Fatalf("replaced mode not shown: query %q", p.Query())
	}
}

func TestFilterMarksMatches(t *testing.T) {
	got := Filter(items("Save File", "Close Editor"), "sf")
	if len(got) != 1 || got[0].Label != "Save File" || len(got[0].Positions) != 2 {
		t.Fatalf("filtered %+v", got)
	}
}

func TestRowActionAndAlternateAccept(t *testing.T) {
	names := []string{"one", "two"}
	var removed, accepted, alternate string
	p := New()
	p.Show(Mode{
		Label: "Open Recent",
		Search: func(_ string, done func([]Item)) {
			var out []Item
			for _, name := range names {
				out = append(out, Item{ID: name, Label: name, Action: &Action{Icon: icons.Close, Label: "Remove " + name, Run: func() {
					removed = name
					names = slices.DeleteFunc(names, func(n string) bool { return n == name })
				}}})
			}
			done(out)
		},
		Accept:    func(it Item) { accepted = it.ID },
		AcceptAlt: func(it Item) { alternate = it.ID },
	})
	tt := ui.NewTester(p.View, testViewW, testViewH)
	if err := tt.Click("Remove one"); err != nil || removed != "one" {
		t.Fatalf("remove button: %v, removed %q", err, removed)
	}
	tt.Frame()
	if !p.IsOpen() || tt.HasText("one") || !tt.HasText("two") {
		t.Fatalf("after removing: open %v, items %v", p.IsOpen(), p.items.Peek())
	}
	tt.Key(ui.Super, ui.KeyEnter)
	if alternate != "two" || accepted != "" || p.IsOpen() {
		t.Fatalf("Cmd+Enter: alternate %q, accepted %q, open %v", alternate, accepted, p.IsOpen())
	}
}

func TestDismissRunsOnCloseAndOnReplacementButNotOnAccept(t *testing.T) {
	var dismissed, accepted int
	mode := Mode{Label: "Go to Line", Search: Static(items("one")), Accept: func(Item) { accepted++ }, Dismiss: func() { dismissed++ }}
	p := New()
	p.Show(mode)
	p.Close()
	p.Show(mode)
	p.Show(Mode{Label: "Other"})
	if dismissed != 2 {
		t.Fatalf("dismissed %d times after Close and a replacing Show, want 2", dismissed)
	}
	p.Show(mode)
	p.Accept()
	if accepted != 1 || dismissed != 2 || p.IsOpen() {
		t.Fatalf("accepted %d, dismissed %d, open %v; Accept must close without dismissing", accepted, dismissed, p.IsOpen())
	}
}

func TestDisabledItemKeepsThePaletteOpen(t *testing.T) {
	var accepted int
	p := New()
	p.Show(Mode{Label: "Go to Line", Search: func(_ string, done func([]Item)) { done([]Item{{Label: "Invalid", Disabled: true}}) }, Accept: func(Item) { accepted++ }})
	p.Accept()
	if accepted != 0 || !p.IsOpen() {
		t.Fatalf("accepted %d, open %v; a disabled item must do nothing", accepted, p.IsOpen())
	}
}
