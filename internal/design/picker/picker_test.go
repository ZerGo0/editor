package picker

import (
	"strings"
	"testing"

	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	testWidth  = 900
	testHeight = 700
	dialogName = "Search Everywhere"
)

type harness struct {
	tab     *ui.Signal[int]
	query   *ui.Signal[string]
	open    *ui.Signal[bool]
	results *ResultsState
	rows    []Row
	clicked int
	closed  bool
	next    bool
	prev    bool
}

func newHarness() *harness {
	h := &harness{clicked: none, tab: ui.NewSignal(0), query: ui.NewSignal(""), open: ui.NewSignal(true), results: NewResultsState()}
	h.rows = []Row{
		{Kind: RowHeader, Title: "Files"},
		{Item: list.Item{Label: "a.go"}},
		{Item: list.Item{Label: "b.go"}},
		{Kind: RowMore, Title: "More files (3)", Hidden: 3},
		{Kind: RowHeader, Title: "Actions"},
		{Item: list.Item{Label: "Save"}, Keys: "⌘S"},
	}
	h.results.Clamp(h.rows)
	return h
}

func (h *harness) view() {
	ui.Show(h.open, func() {
		Dialog(dialogName, DialogOptions{OnClose: h.close}, func() {
			Header(func() { Tabs("Scope", h.tab, []Tab{{Title: "All"}, {Title: "Files"}}) }, nil)
			in := Query(dialogName, h.query, QueryOptions{Placeholder: "Type to search", OnKeys: h.keys})
			Results(h.results, ResultsOptions{Label: "Results", Input: func() ui.Element { return in }, OnAccept: func(i int) { h.clicked = i }})
		})
	})
}

func (h *harness) close() {
	h.closed = true
	h.open.Set(false)
}

func (h *harness) keys(k Keys) {
	switch {
	case k.Down:
		h.results.Move(1)
	case k.Up:
		h.results.Move(-1)
	}
	h.next, h.prev = h.next || k.Next, h.prev || k.Previous
}

func TestResultsSkipHeadersAndKeepFocusInQuery(t *testing.T) {
	h := newHarness()
	tt := ui.NewTester(h.view, testWidth, testHeight)
	tt.Frame()
	if h.results.Selected.Peek() != 1 {
		t.Fatalf("selected %d, want the first item (1)", h.results.Selected.Peek())
	}
	tt.Key(0, ui.KeyDown)
	tt.Key(0, ui.KeyDown)
	tt.Key(0, ui.KeyDown)
	if h.results.Selected.Peek() != 5 {
		t.Fatalf("selected %d after three Down keys, want 5 (headers are skipped)", h.results.Selected.Peek())
	}
	tt.Key(0, ui.KeyDown)
	if h.results.Selected.Peek() != 1 {
		t.Fatalf("selected %d after wrapping, want 1", h.results.Selected.Peek())
	}
	tt.Key(0, ui.KeyUp)
	if h.results.Selected.Peek() != 5 {
		t.Fatalf("selected %d after Up from the first item, want 5", h.results.Selected.Peek())
	}
	tt.Type("ab")
	if h.query.Peek() != "ab" {
		t.Fatalf("query %q: typing did not reach the query field", h.query.Peek())
	}
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads: %v", u)
	}
}

func TestRowClickAndKeys(t *testing.T) {
	h := newHarness()
	tt := ui.NewTester(h.view, testWidth, testHeight)
	tt.Click("b.go")
	if h.clicked != 2 {
		t.Fatalf("clicked %d, want 2", h.clicked)
	}
	for _, a := range tt.AccessAll() {
		if a.Name == "More files (3)" {
			return
		}
	}
	t.Fatal("the more row is not shown")
}

func TestTabAndShiftTabReachTheDialog(t *testing.T) {
	h := newHarness()
	tt := ui.NewTester(h.view, testWidth, testHeight)
	tt.Frame()
	tt.Key(0, ui.KeyTab)
	if !h.next {
		t.Fatal("Tab did not reach the query handler")
	}
	tt.Key(ui.Shift, ui.KeyTab)
	if !h.prev {
		t.Fatal("Shift+Tab did not reach the query handler")
	}
}

func TestTabsSelectOnClick(t *testing.T) {
	h := newHarness()
	tt := ui.NewTester(h.view, testWidth, testHeight)
	tt.Click("Files")
	if h.tab.Peek() != 1 {
		t.Fatalf("tab %d, want 1", h.tab.Peek())
	}
	if _, ok := tt.AccessByRole(ui.RoleTab, "All"); !ok {
		t.Fatal("tabs have no tab role")
	}
}

func TestEscapeClosesDialog(t *testing.T) {
	h := newHarness()
	tt := ui.NewTester(h.view, testWidth, testHeight)
	if _, ok := tt.AccessByRole(ui.RoleDialog, dialogName); !ok {
		t.Fatal("dialog has no dialog role")
	}
	tt.Key(0, ui.KeyEscape)
	if !h.closed {
		t.Fatal("Escape does not close the dialog")
	}
}

func TestQuerySelectAllReplacesTheOldQuery(t *testing.T) {
	query := ui.NewSignal("old")
	tt := ui.NewTester(func() {
		Query(dialogName, query, QueryOptions{SelectAll: true})
	}, testWidth, testHeight)
	tt.Type("new")
	if got := query.Peek(); got != "new" {
		t.Fatalf("query = %q, want the old query replaced", got)
	}
}

func TestEmptyResults(t *testing.T) {
	s := NewResultsState()
	s.Selected.Set(4)
	tt := ui.NewTester(func() {
		Results(s, ResultsOptions{Label: "Results", Empty: func() { ui.Text("Nothing found") }})
	}, testWidth, testHeight)
	if _, ok := tt.Find("Nothing found"); !ok {
		t.Fatal("empty results show no message")
	}
	if s.Selected.Peek() != none {
		t.Fatalf("selected %d on empty results", s.Selected.Peek())
	}
}

func TestPreviewShowsEditorMessageAndBusyStates(t *testing.T) {
	st := &editor.State{Buffer: editor.NewBuffer("package main\n"), ReadOnly: true}
	shown := ui.NewSignal[*editor.State](nil)
	message, busy := ui.NewSignal("Select a file to preview it"), ui.NewSignal(false)
	tt := ui.NewTester(func() {
		Preview(shown.Get, PreviewOptions{Label: "Preview", Message: message.Get, Busy: busy.Get})
	}, testWidth, testHeight)
	if !tt.HasText(message.Peek()) {
		t.Fatal("an empty preview shows no message")
	}
	box, ok := tt.AccessByRole(ui.RoleGroup, "Preview")
	if !ok || box.Bounds.H > 220 {
		t.Fatalf("preview box %+v", box)
	}
	shown.Set(st)
	tt.Frame()
	found := false
	for _, a := range tt.AccessAll() {
		found = found || strings.Contains(a.Value, "package main")
	}
	if !found {
		t.Fatal("the preview does not hold its text")
	}
	shown.Set(nil)
	busy.Set(true)
	message.Set("Loading preview...")
	tt.Frame()
	if !tt.HasText(message.Peek()) {
		t.Fatal("a busy preview shows no loading text")
	}
}

func TestDialogClosesWhenTheWindowDeactivates(t *testing.T) {
	h := newHarness()
	tt := ui.NewTester(h.view, testWidth, testHeight)
	tt.Frame()
	tt.SetWindowActive(false)
	tt.Frame()
	if !h.closed {
		t.Fatal("the dialog stays open in an inactive window")
	}
}

func TestDialogGivesTheFocusBackToTheOpener(t *testing.T) {
	const fieldLabel = "Notes"
	text := ui.NewSignal("")
	h := newHarness()
	h.open.Set(false)
	tt := ui.NewTester(func() {
		ui.TextInputBase(text).Label(fieldLabel)
		h.view()
	}, testWidth, testHeight)
	tt.Frame()
	notes, _ := tt.AccessNamed(fieldLabel)
	tt.ClickAt(ui.Point{X: notes.Bounds.X + notes.Bounds.W/2, Y: notes.Bounds.Y + notes.Bounds.H/2})
	tt.Frame()
	h.open.Set(true)
	tt.Frame()
	tt.Key(0, ui.KeyEscape)
	tt.Frame()
	tt.Frame()
	if !tt.Focused(fieldLabel) {
		t.Fatal("Escape did not give the focus back to the field that had it")
	}
}

func TestResultsNameEachOptionAndCountThem(t *testing.T) {
	h := newHarness()
	tt := ui.NewTester(h.view, testWidth, testHeight)
	tt.Frame()
	tt.Frame()
	opt, ok := tt.AccessByRole(ui.RoleListItem, "b.go")
	if !ok || opt.PosInSet != 2 || opt.SetSize != 4 {
		t.Fatalf("option b.go = %+v, want position 2 of 4 (the more row is an option too)", opt)
	}
	if first, _ := tt.AccessByRole(ui.RoleListItem, "a.go"); !first.Selected {
		t.Fatal("the selected option does not report it is selected")
	}
	if _, ok := tt.AccessByRole(ui.RoleHeading, "Files"); !ok {
		t.Fatal("group headers have no heading role")
	}
	if _, ok := tt.AccessByRole(ui.RoleStatus, "6 results"); !ok {
		t.Fatal("the status does not count the shown results and the results behind the more row")
	}
}
