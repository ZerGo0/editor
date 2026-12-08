package chrome

import (
	"slices"
	"testing"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
)

const (
	testWidth        = 600
	testHeight       = 200
	narrowStripWidth = 300
)

type history map[string]action.CommandInfo

func (h history) Lookup(id string) (action.CommandInfo, bool) {
	info, ok := h[id]
	return info, ok
}

func (h history) Run(string) {}

func TestNavButtons(t *testing.T) {
	action.SetCommands(history{"back": {Title: "Go Back", Keys: "⌃-"}, "forward": {Title: "Go Forward", Disabled: true}})
	t.Cleanup(func() { action.SetCommands(nil) })
	menu := func(m *ui.Menu) { action.Item(m, "main.go", action.ItemOptions{}) }
	tt := ui.NewTester(func() {
		ui.Row().Children(func() {
			NavButton(icons.ArrowLeft, "back", menu)
			NavButton(icons.ArrowRight, "forward", menu)
		})
	}, testWidth, testHeight)
	back, ok := tt.AccessByRole(ui.RoleButton, "Go Back")
	if !ok || back.Disabled || back.Description != "Go Back (⌃-)" {
		t.Fatalf("back = %+v", back)
	}
	if fwd, _ := tt.AccessNamed("Go Forward"); !fwd.Disabled {
		t.Fatal("forward shows enabled with no history")
	}
}

func TestNavButtonsSkipHistoryAnchor(t *testing.T) {
	action.SetCommands(history{"back": {Title: "Go Back", Disabled: true}, "forward": {Title: "Go Forward", Disabled: true}})
	t.Cleanup(func() { action.SetCommands(nil) })
	menu := func(m *ui.Menu) { action.Item(m, "main.go", action.ItemOptions{}) }
	tt := ui.NewTester(func() {
		ui.Row().Children(func() {
			NavButton(icons.ArrowLeft, "back", menu)
			NavButton(icons.ArrowRight, "forward", menu)
			ui.Button("Next")
		})
	}, testWidth, testHeight)
	tt.Key(0, ui.KeyTab)
	if !tt.Focused("Next") {
		t.Fatal("Tab stops at a hidden history anchor")
	}
}

func TestActivityBarPassesFocusToSelectedTab(t *testing.T) {
	selected := ui.NewSignal(1)
	items := []Activity{{Icon: icons.Folder, Label: "Explorer"}, {Icon: icons.Search, Label: "Search"}}
	var bar ui.Element
	tt := ui.NewTester(func() {
		ui.Row().Children(func() {
			bar = ActivityBar("Activity Bar", selected, func() []Activity { return items }, nil)
			ui.Button("Focus Bar").OnClick(func() { bar.Focus() })
		})
	}, testWidth, testHeight)
	if err := tt.Click("Focus Bar"); err != nil {
		t.Fatal(err)
	}
	tt.Frame()
	if !tt.Focused("Search") || tt.Focused("Explorer") {
		t.Fatal("focus stays on the bar, want the selected tab")
	}
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads: %v", u)
	}
}

func stripTester(selected *ui.Signal[int], tabs func() []Tab, o TabStripOptions, width float32) *ui.Tester {
	o.Label = "Editors"
	return ui.NewTester(func() { TabStrip(selected, tabs, o) }, width, testHeight)
}

func staticTabs(tabs ...Tab) func() []Tab {
	return func() []Tab { return tabs }
}

func TestTabStrip(t *testing.T) {
	selected, closed := ui.NewSignal(0), -1
	tabs := staticTabs(Tab{Label: "a.go"}, Tab{Label: "b.go", Dirty: true})
	tt := stripTester(selected, tabs, TabStripOptions{OnClose: func(i int) { closed = i }}, testWidth)
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads: %v", u)
	}
	if info, ok := tt.AccessByRole(ui.RoleTab, "a.go"); !ok || !info.Selected {
		t.Fatalf("tab = %+v, want the chosen tab", info)
	}
	if _, ok := tt.AccessByRole(ui.RoleTab, "b.go"+accessSeparator+dirtyLabel); !ok {
		t.Fatal("dirty tab shows no dirty mark")
	}
	if got := (Tab{Label: "c.go", Dirty: true, Deleted: true, ReadOnly: true}).accessName(); got != "c.go"+accessSeparator+dirtyLabel+accessSeparator+deletedLabel+accessSeparator+readOnlyText {
		t.Fatalf("access name = %q", got)
	}
	if err := tt.Click(closeLabel + " a.go"); err != nil {
		t.Fatal(err)
	}
	if closed != 0 {
		t.Fatalf("closed %d, want 0", closed)
	}
}

func TestTabStripFollowsTabChanges(t *testing.T) {
	tabs := ui.NewSignalFunc([]Tab{{Label: "a.go"}, {Label: "b.go"}}, nil)
	tt := stripTester(ui.NewSignal(0), tabs.Get, TabStripOptions{}, testWidth)
	tabs.Set([]Tab{{Label: "a.go"}, {Label: "b.go", Dirty: true, ReadOnly: true}})
	tt.Frame()
	if _, ok := tt.AccessByRole(ui.RoleTab, "b.go"+accessSeparator+dirtyLabel+accessSeparator+readOnlyText); !ok {
		t.Fatal("tab does not follow its new state")
	}
}

func TestTabStripShowsCloseOnHover(t *testing.T) {
	doubled, closed := -1, -1
	tabs := staticTabs(Tab{Label: "a.go"}, Tab{Label: "b.go"}, Tab{Label: "c.go", Dirty: true})
	tt := stripTester(ui.NewSignal(0), tabs, TabStripOptions{OnDoubleClick: func(i int) { doubled = i }, OnClose: func(i int) { closed = i }}, testWidth)
	if err := tt.Click(closeLabel + " b.go"); err == nil {
		t.Fatal("an idle tab shows its close button")
	}
	for i, name := range []string{"b.go", "c.go"} {
		at, _ := tt.Find(name)
		tt.MoveTo(at.Center())
		if err := tt.Click(closeLabel + " " + name); err != nil || closed != i+1 {
			t.Fatalf("hovered %s: close = %v, closed %d", name, err, closed)
		}
	}
	at, _ := tt.Find("c.go")
	tt.ClickAt(at.Center())
	tt.ClickCount(at.Center(), doubleClick)
	if doubled != 2 {
		t.Fatalf("double click on tab %d, want 2", doubled)
	}
}

func TestTabStripWheelScrollsAcross(t *testing.T) {
	tabs := staticTabs(Tab{Label: "alpha.go"}, Tab{Label: "bravo.go"}, Tab{Label: "charlie.go"}, Tab{Label: "delta.go"})
	tt := stripTester(ui.NewSignal(0), tabs, TabStripOptions{}, narrowStripWidth)
	before, _ := tt.Find("alpha.go")
	tt.Wheel(before.Center(), 0, before.W, true, 0)
	tt.Frame()
	if after, _ := tt.Find("alpha.go"); after.X >= before.X {
		t.Fatal("the wheel does not scroll the tabs across")
	}
}

func TestViewTabsFollowTabsAndKeys(t *testing.T) {
	selected, chosen := ui.NewSignal(0), -1
	tabs := ui.NewSignalFunc([]ViewTab{{Title: "Problems", Badge: 2}, {Title: "Output"}}, nil)
	var bar ui.Element
	tt := ui.NewTester(func() {
		ui.Row().Children(func() {
			bar = ViewTabs("Panel", selected, tabs.Get, func(i int) { chosen = i })
			ui.Button("Focus Panel").OnClick(func() { bar.Focus() })
		})
	}, testWidth, testHeight)
	if err := tt.Click("Output"); err != nil || chosen != 1 {
		t.Fatalf("click: %v, chosen %d", err, chosen)
	}
	tabs.Set([]ViewTab{{Title: "Problems", Badge: 3}, {Title: "Output"}, {Title: "Terminal"}})
	tt.Frame()
	if info, _ := tt.AccessByRole(ui.RoleTab, "Output"); !info.Selected {
		t.Fatal("the chosen tab is lost when the tabs change")
	}
	if err := tt.Click("Focus Panel"); err != nil || !tt.Focused("Output") {
		t.Fatalf("focus: %v, want it on the chosen tab", err)
	}
	tt.Key(0, ui.KeyRight)
	if chosen != 2 {
		t.Fatalf("arrow key chose %d, want 2", chosen)
	}
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads: %v", u)
	}
}

func TestTabStripOffersTheOpenedEditorsWhenTabsOverflow(t *testing.T) {
	selected := ui.NewSignal(0)
	many := []Tab{{Label: "alpha.go"}, {Label: "bravo.go"}, {Label: "charlie.go"}, {Label: "delta.go"}, {Label: "echo.go"}, {Label: "foxtrot.go"}}
	few := many[:1]
	tabs := ui.NewSignalFunc(many, nil)
	tt := stripTester(selected, tabs.Get, TabStripOptions{OnSelect: func(int) {}}, narrowStripWidth)
	tt.Frame()
	tt.Frame()
	if _, ok := tt.AccessNamed(openedLabel); !ok {
		t.Fatal("no opened editors button for overflowing tabs")
	}
	tabs.Set(few)
	tt.Frame()
	tt.Frame()
	if _, ok := tt.AccessNamed(openedLabel); ok {
		t.Fatal("opened editors button shows without overflow")
	}
}

func TestTabStripMiddleClickClosesTabAtOnce(t *testing.T) {
	tabs := ui.NewSignalFunc([]Tab{{Label: "a.go"}, {Label: "b.go"}}, nil)
	closeTab := func(i int) { tabs.Set(slices.Delete(slices.Clone(tabs.Peek()), i, i+1)) }
	tt := stripTester(ui.NewSignal(0), tabs.Get, TabStripOptions{OnAuxClick: closeTab}, testWidth)
	at, ok := tt.Find("a.go")
	if !ok {
		t.Fatal("no a.go tab")
	}
	center := at.Center()
	tt.MoveTo(center)
	tt.PressButton(center, middleButton, 1)
	tt.ReleaseButton(center, middleButton)
	if _, open := tt.AccessByRole(ui.RoleTab, "a.go"); open {
		t.Fatal("a.go tab still shows after a middle click")
	}
}

func TestStatusItemIsAButtonOnlyWhenItActs(t *testing.T) {
	tt := ui.NewTester(func() {
		ui.Row().Children(func() {
			StatusItem("UTF-8", StatusOptions{Label: "File Encoding: UTF-8", OnClick: func() {}})
			StatusItem("Large file", StatusOptions{Tooltip: "This file is large"})
		})
	}, 600, 40)
	tt.Frame()
	if _, ok := tt.AccessByRole(ui.RoleButton, "File Encoding: UTF-8"); !ok {
		t.Fatal("a status item with an action is not a button")
	}
	if _, ok := tt.AccessByRole(ui.RoleStatus, "Large file"); !ok {
		t.Fatal("a status item without an action is not a status")
	}
	if _, ok := tt.AccessByRole(ui.RoleButton, "Large file"); ok {
		t.Fatal("a status item without an action is a button")
	}
}
