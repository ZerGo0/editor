package list

import (
	"testing"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	testWidth  = 400
	testHeight = 200
)

func name(n string) string { return n }

func rowView(sel *ui.Signal[string]) func() {
	names := []string{"a.go", "b.go"}
	return func() {
		View(names, name, ViewOptions[string, string]{Label: "Changes", Select: sel}, func(n string) Item {
			return Item{Label: n, Icon: icons.File, Actions: func() {
				action.IconButton(icons.Plus, "Stage "+n, action.IconOptions{})
			}}
		})
	}
}

func TestViewKeepsFixedHeight(t *testing.T) {
	const fixed = 60
	names := []string{"a.go", "b.go", "c.go", "d.go", "e.go"}
	tt := ui.NewTester(func() {
		ui.Column().Style(s.Height(testHeight)).Children(func() {
			View(names, name, ViewOptions[string, string]{Label: "Fixed", Height: fixed}, func(n string) Item { return Item{Label: n} })
			ui.Column().Style(s.Grow(1)).Label("Rest")
		})
	}, testWidth, testHeight)
	l, ok := tt.AccessByRole(ui.RoleList, "Fixed")
	if !ok || l.Bounds.H != fixed {
		t.Fatalf("list bounds %v; want a height of %d px", l.Bounds, fixed)
	}
}

func TestViewLabelsTheRowsOfTheLatestItemsAfterTheListComesBack(t *testing.T) {
	names := ui.NewSignalFunc([]string{"a.go"}, nil)
	shown := ui.NewSignal(true)
	tt := ui.NewTester(func() {
		ui.Show(shown, func() {
			View(names, name, ViewOptions[string, string]{Label: "Changes"}, func(n string) Item { return Item{Label: n} })
		})
	}, testWidth, testHeight)
	shown.Set(false)
	tt.Frame()
	names.Set([]string{"a.go", "b.go", "c.go"})
	shown.Set(true)
	tt.Frame()
	if _, ok := tt.AccessByRole(ui.RoleListItem, "c.go"); !ok {
		t.Fatal("the last row is not labelled c.go")
	}
}

func TestViewUsesTheRowLabelOption(t *testing.T) {
	tt := ui.NewTester(func() {
		View([]string{"a.go"}, name, ViewOptions[string, string]{Label: "Files", RowLabel: func(string) string { return "custom" }},
			func(n string) Item { return Item{Label: n} })
	}, testWidth, testHeight)
	if _, ok := tt.AccessByRole(ui.RoleListItem, "custom"); !ok {
		t.Fatal("the row is not labelled custom")
	}
}

func TestRowActionsShowOnKeyboardFocus(t *testing.T) {
	sel := ui.NewSignal("")
	tt := ui.NewTester(rowView(sel), testWidth, testHeight)
	if _, ok := tt.AccessNamed("Stage a.go"); ok {
		t.Fatal("row actions show before hover or focus")
	}
	tt.Key(0, ui.KeyTab)
	tt.Key(0, ui.KeyDown)
	tt.Frame()
	if sel.Peek() == "" {
		t.Fatal("arrow keys do not choose a row")
	}
	if _, ok := tt.AccessNamed("Stage " + sel.Peek()); !ok {
		t.Fatal("row actions do not show on the focused row")
	}
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads: %v", u)
	}
}

func TestRowActionsShowOnHover(t *testing.T) {
	tt := ui.NewTester(rowView(nil), testWidth, testHeight)
	if err := tt.Hover("b.go"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	if _, ok := tt.AccessNamed("Stage b.go"); !ok {
		t.Fatal("row actions do not show on the hovered row")
	}
	if _, ok := tt.AccessNamed("Stage a.go"); ok {
		t.Fatal("row actions show on a row that is not hovered")
	}
}

func TestRowClicksChooseAndRunTheItem(t *testing.T) {
	sel := ui.NewSignal("")
	var clicked, opened, closed string
	tt := ui.NewTester(func() {
		View([]string{"a.go", "b.go"}, name, ViewOptions[string, string]{Label: "Changes", Select: sel}, func(n string) Item {
			return Item{Label: n, OnClick: func() { clicked = n }, OnDoubleClick: func() { opened = n }, OnAuxClick: func() { closed = n }}
		})
	}, testWidth, testHeight)
	r, ok := tt.Find("b.go")
	if !ok {
		t.Fatal("row b.go is not drawn")
	}
	at := ui.Point{X: r.X + r.W/2, Y: r.Y + r.H/2}
	tt.ClickAt(at)
	tt.Frame()
	if sel.Peek() != "b.go" || clicked != "b.go" || opened != "" {
		t.Fatalf("after a click: chosen %q, clicked %q, opened %q", sel.Peek(), clicked, opened)
	}
	clicked = ""
	tt.PressButton(at, 0, 2)
	tt.ReleaseButton(at, 0)
	tt.Frame()
	if opened != "b.go" || clicked != "" {
		t.Fatalf("after a double click: clicked %q, opened %q", clicked, opened)
	}
	tt.PressButton(at, middleButton, 1)
	tt.ReleaseButton(at, middleButton)
	tt.Frame()
	if closed != "b.go" {
		t.Fatalf("after a middle click: closed %q", closed)
	}
}

func TestSpansMarkMatches(t *testing.T) {
	spans := Spans("gallery", []int{0, 1}, s.Transparent, s.Transparent)
	if len(spans) != 2 || spans[0].Text != "ga" || spans[1].Text != "llery" {
		t.Fatalf("spans = %+v", spans)
	}
	if spans := Spans("go", []int{5}, s.Transparent, s.Transparent); len(spans) != 1 {
		t.Fatalf("out-of-range match changed the spans: %+v", spans)
	}
}
