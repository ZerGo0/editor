package field

import (
	"math"
	"testing"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	testWidth   = 400
	testHeight  = 200
	narrowWidth = 200
)

func TestTextInputError(t *testing.T) {
	value := ui.NewSignal("main.go/")
	tt := ui.NewTester(func() {
		TextInput("File name", value, InputOptions{Error: func() string { return "Name cannot end with a slash." }})
	}, testWidth, testHeight)
	info, ok := tt.AccessByRole(ui.RoleTextField, "File name")
	if !ok || !info.Invalid {
		t.Fatalf("input = %+v, want an invalid text field", info)
	}
	if _, ok := tt.AccessByRole(ui.RoleAlert, "Name cannot end with a slash."); !ok {
		t.Fatal("error message is not announced")
	}
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads %v", u)
	}
}

func TestSearchInputEscapeClears(t *testing.T) {
	query := ui.NewSignal("design")
	tt := ui.NewTester(func() {
		SearchInput("Search", query, SearchOptions{AutoFocus: true})
	}, testWidth, testHeight)
	if _, ok := tt.AccessNamed("Clear Search"); !ok {
		t.Fatal("search input has no clear button")
	}
	tt.Key(0, ui.KeyEscape)
	tt.Frame()
	if query.Peek() != "" {
		t.Fatalf("query = %q after Escape, want empty", query.Peek())
	}
	if _, ok := tt.AccessNamed("Clear Search"); ok {
		t.Fatal("empty search input shows a clear button")
	}
	if u := tt.Untracked(); len(u) != 0 {
		t.Fatalf("untracked reads %v", u)
	}
}

func TestTextAreaFontSize(t *testing.T) {
	const bigFont = 16
	tt := ui.NewTester(func() {
		ui.Column().Children(func() {
			TextArea("Small", ui.NewSignal(""), AreaOptions{})
			TextArea("Big", ui.NewSignal(""), AreaOptions{FontSize: bigFont})
		})
	}, testWidth, testHeight)
	s, okSmall := tt.AccessByRole(ui.RoleTextField, "Small")
	b, okBig := tt.AccessByRole(ui.RoleTextField, "Big")
	if !okSmall || !okBig || b.Bounds.H <= s.Bounds.H {
		t.Fatalf("text area heights: default %v, %d px font %v; want the larger font to give a taller line", s.Bounds.H, bigFont, b.Bounds.H)
	}
}

func TestToggleMeetsHitTarget(t *testing.T) {
	tt := ui.NewTester(func() {
		TextInput("Find", ui.NewSignal(""), InputOptions{Toggles: []Toggle{{Icon: icons.CaseSensitive, Label: "Match Case", On: ui.NewSignal(false)}}})
	}, testWidth, testHeight)
	b, ok := tt.AccessByRole(ui.RoleToggleButton, "Match Case")
	if !ok || b.Bounds.W < token.HitTargetMin.Px() || b.Bounds.H < token.HitTargetMin.Px() {
		t.Fatalf("toggle bounds %v; want at least %v px", b.Bounds, token.HitTargetMin.Px())
	}
}

func TestMultilineTrailingControlsCentreOnFirstLine(t *testing.T) {
	tt := ui.NewTester(func() {
		toggles := []Toggle{{Icon: icons.CaseSensitive, Label: "Match Case", On: ui.NewSignal(false)}}
		ui.Column().Children(func() {
			TextInput("One", ui.NewSignal(""), InputOptions{Toggles: toggles, ID: "one"})
			TextArea("Many", ui.NewSignal(""), AreaOptions{MinLines: 3, Toggles: toggles, Actions: []Action{{Icon: icons.Close, Label: "Clear"}}, ID: "many"})
		})
	}, testWidth, testHeight)
	var single, multi, clear ui.AccessInfo
	for _, a := range tt.AccessAll() {
		switch {
		case a.Name == "Match Case" && single.Name == "":
			single = a
		case a.Name == "Match Case":
			multi = a
		case a.Name == "Clear":
			clear = a
		}
	}
	oneIn, okOne := tt.AccessByRole(ui.RoleTextField, "One")
	manyIn, okMany := tt.AccessByRole(ui.RoleTextField, "Many")
	if !okOne || !okMany || multi.Name == "" || clear.Name == "" {
		t.Fatal("a field, toggle or action is missing")
	}
	want := single.Bounds.Y + single.Bounds.H/2 - oneIn.Bounds.Y
	for _, b := range []ui.Rect{multi.Bounds, clear.Bounds} {
		if got := b.Y + b.H/2 - manyIn.Bounds.Y; got != want {
			t.Fatalf("multi-line control centre at +%v; the first line centre is at +%v", got, want)
		}
	}
	if y := manyIn.Bounds.Y + token.PadInputY.Px(); y != float32(math.Round(float64(y))) {
		t.Fatalf("first line top %v is not on a whole px", y)
	}
}

func TestTrailingActionRunsUnlessDisabled(t *testing.T) {
	runs := 0
	disabled := ui.NewSignal(true)
	tt := ui.NewTester(func() {
		TextInput("Message", ui.NewSignal(""), InputOptions{Actions: []Action{{Icon: icons.Close, Label: "Send", Disabled: disabled.Get, Run: func() { runs++ }}}})
	}, testWidth, testHeight)
	tt.Click("Send")
	if runs != 0 {
		t.Fatal("a disabled action ran")
	}
	disabled.Set(false)
	tt.Frame()
	tt.Click("Send")
	if runs != 1 {
		t.Fatalf("action ran %d times; want 1", runs)
	}
}

func TestSwallowedTextIsDropped(t *testing.T) {
	value := ui.NewSignal("")
	tt := ui.NewTester(func() {
		TextInput("Name", value, InputOptions{AutoFocus: true})
	}, testWidth, testHeight)
	Swallow("x")
	tt.Type("ax")
	if got := value.Peek(); got != "a" {
		t.Fatalf("value = %q after a swallowed key; want %q", got, "a")
	}
	tt.Type("x")
	if got := value.Peek(); got != "ax" {
		t.Fatalf("value = %q after the swallowed text was dropped once; want %q", got, "ax")
	}
}

func TestTextAreaTooltipShowsCutPlaceholder(t *testing.T) {
	const long = "Describe the changes in a sentence that is far too long to show on one line of a narrow text area"
	value := ui.NewSignal("")
	tt := ui.NewTester(func() {
		ui.Column().Style(s.Width(narrowWidth)).Children(func() {
			TextArea("Notes", value, AreaOptions{Placeholder: long})
		})
	}, testWidth, testHeight)
	tt.Frame()
	if a, ok := tt.AccessByRole(ui.RoleTextField, "Notes"); !ok || a.Description != long {
		t.Fatalf("cut placeholder description %q; want the full placeholder", a.Description)
	}
	value.Set("typed")
	tt.Frame()
	if a, _ := tt.AccessByRole(ui.RoleTextField, "Notes"); a.Description != "" {
		t.Fatalf("description %q with text; want none", a.Description)
	}
}

func TestErrorFollowsItsFunction(t *testing.T) {
	problem := ui.NewSignal("")
	tt := ui.NewTester(func() {
		TextInput("Branch", ui.NewSignal(""), InputOptions{Error: problem.Get})
	}, testWidth, testHeight)
	if info, _ := tt.AccessByRole(ui.RoleTextField, "Branch"); info.Invalid {
		t.Fatal("input is invalid without an error")
	}
	if _, ok := tt.AccessByRole(ui.RoleAlert, ""); ok {
		t.Fatal("an empty error is announced")
	}
	problem.Set("Branch exists.")
	tt.Frame()
	if info, _ := tt.AccessByRole(ui.RoleTextField, "Branch"); !info.Invalid {
		t.Fatal("input is not invalid after the error is set")
	}
	if _, ok := tt.AccessByRole(ui.RoleAlert, "Branch exists."); !ok {
		t.Fatal("error message is not announced")
	}
}
