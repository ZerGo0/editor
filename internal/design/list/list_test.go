package list

import (
	"testing"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

const (
	testWidth  = 400
	testHeight = 200
)

func rowView(state *ui.ListState) func(c *ui.Context) {
	names := []string{"a.go", "b.go"}
	return func(c *ui.Context) {
		View(c, state, len(names), ViewOptions{Label: "Changes"}, func(i int) Item {
			return Item{Label: names[i], Icon: icons.File, Actions: func(c *ui.Context) {
				action.IconButton(c, icons.Plus, "Stage "+names[i], action.IconOptions{})
			}}
		})
	}
}

func TestViewKeepsFixedHeight(t *testing.T) {
	const fixed = 60
	names := []string{"a.go", "b.go", "c.go", "d.go", "e.go"}
	tt := ui.NewTester(func(c *ui.Context) {
		ui.Column(c).Height(testHeight).Children(func() {
			View(c, &ui.ListState{}, len(names), ViewOptions{Label: "Fixed", Height: fixed}, func(i int) Item { return Item{Label: names[i]} })
			ui.Column(c).Grow(1).Label("Rest")
		})
	}, testWidth, testHeight)
	l, ok := tt.AccessByRole(ui.RoleList, "Fixed")
	if !ok || l.Bounds.H != fixed {
		t.Fatalf("list bounds %v; want a height of %d px", l.Bounds, fixed)
	}
}

func TestViewLabelsTheRowsOfTheLatestFrameAfterTheListComesBack(t *testing.T) {
	var state ui.ListState
	names := []string{"a.go"}
	shown := true
	tt := ui.NewTester(func(c *ui.Context) {
		rows := names
		if shown {
			View(c, &state, len(rows), ViewOptions{Label: "Changes"}, func(i int) Item { return Item{Label: rows[i]} })
		}
	}, testWidth, testHeight)
	shown = false
	tt.Frame()
	shown, names = true, []string{"a.go", "b.go", "c.go"}
	tt.Frame()
	if got := state.Label(len(names) - 1); got != "c.go" {
		t.Fatalf("label of the last row = %q; want c.go", got)
	}
}

func TestViewUsesTheRowLabelOption(t *testing.T) {
	var state ui.ListState
	ui.NewTester(func(c *ui.Context) {
		View(c, &state, 1, ViewOptions{Label: "Files", RowLabel: func(int) string { return "custom" }}, func(int) Item { return Item{Label: "a.go"} })
	}, testWidth, testHeight)
	if got := state.Label(0); got != "custom" {
		t.Fatalf("label = %q; want custom", got)
	}
}

func TestRowActionsShowOnKeyboardFocus(t *testing.T) {
	selected := -1
	state := &ui.ListState{Selected: &selected}
	tt := ui.NewTester(rowView(state), testWidth, testHeight)
	if _, ok := tt.Access("Stage a.go"); ok {
		t.Fatal("row actions show before hover or focus")
	}
	tt.Key(0, ui.KeyTab)
	tt.Key(0, ui.KeyDown)
	tt.Frame()
	if selected < 0 {
		t.Fatal("arrow keys do not choose a row")
	}
	if _, ok := tt.Access("Stage " + []string{"a.go", "b.go"}[selected]); !ok {
		t.Fatal("row actions do not show on the focused row")
	}
}

func TestSpansMarkMatches(t *testing.T) {
	spans := Spans("gallery", []int{0, 1}, ui.Transparent, ui.Transparent)
	if len(spans) != 2 || spans[0].Text != "ga" || spans[1].Text != "llery" {
		t.Fatalf("spans = %+v", spans)
	}
	if spans := Spans("go", []int{5}, ui.Transparent, ui.Transparent); len(spans) != 1 {
		t.Fatalf("out-of-range match changed the spans: %+v", spans)
	}
}
