package list

import (
	"testing"

	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

func TestFlatTreeRowsCarryTreeSemantics(t *testing.T) {
	items := []Item{
		{Label: "internal", Branch: true, Open: true, Strong: true, Count: 2},
		{Label: "list.go", Depth: 1, Icon: icons.File, Description: "design", Rich: func(st Style) []ui.Span {
			return []ui.Span{{Text: "list", Style: s.TextColor(st.Highlight)}, {Text: ".go", Style: s.TextColor(st.Text)}}
		}, Trailing: func() { ui.Text("trailing") }},
	}
	tt := ui.NewTester(func() {
		View([]int{0, 1}, func(i int) int { return i }, ViewOptions[int, int]{Label: "Results", Tree: true}, func(i int) Item { return items[i] })
	}, testWidth, testHeight)
	tt.Frame()
	root, ok := tt.AccessByRole(ui.RoleTreeItem, "internal, 2")
	if !ok || !root.Expanded {
		t.Fatalf("branch row = %+v", root)
	}
	if !tt.HasText("list") || !tt.HasText("trailing") || !tt.HasText("design") {
		t.Fatalf("texts %q", tt.Texts())
	}
}

func TestTreeShowsChildrenOfOpenItems(t *testing.T) {
	kids := map[string][]string{"": {"src"}, "src": {"src/main.go"}}
	open := ui.NewSet[string]()
	sel := ui.NewSignal("")
	tt := ui.NewTester(func() {
		Tree(kids[""], name, func(k string) []string { return kids[k] }, ViewOptions[string, string]{Label: "Files", Select: sel, Expanded: open},
			func(k string) Item { return Item{Label: k} })
	}, testWidth, testHeight)
	if tt.HasText("src/main.go") {
		t.Fatal("a closed item shows its children")
	}
	tt.Key(0, ui.KeyTab)
	tt.Key(0, ui.KeyDown)
	tt.Key(0, ui.KeyRight)
	tt.Frame()
	if !open.PeekHas("src") || !tt.HasText("src/main.go") {
		t.Fatalf("Right does not open the chosen item: open %v, texts %q", open.PeekKeys(), tt.Texts())
	}
	item, ok := tt.AccessByRole(ui.RoleTreeItem, "src")
	if !ok || !item.Expanded {
		t.Fatalf("open item = %+v", item)
	}
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads: %v", u)
	}
}
