package dialog

import (
	"testing"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/egoist/mygo/ui"
)

const (
	testWidth  = 800
	testHeight = 600
)

func TestModalOpensAndCloses(t *testing.T) {
	open := ui.NewSignal(true)
	submitted := false
	tt := ui.NewTester(func() {
		Modal(open, "Submit Review", Options{Hint: "Send your verdict."}, func() {
			Actions(func() {
				action.Button("Cancel", action.ButtonOptions{})
				action.Button("Submit", action.ButtonOptions{Variant: action.Primary}).OnClick(func() { submitted = true })
			})
		})
	}, testWidth, testHeight)
	if _, ok := tt.AccessNamed("Submit Review"); !ok {
		t.Fatal("dialog is not labelled with its title")
	}
	if err := tt.Click("Submit"); err != nil || !submitted {
		t.Fatalf("Submit click: %v, submitted %v", err, submitted)
	}
	tt.Key(0, ui.KeyEscape)
	if open.Peek() {
		t.Fatal("Escape does not close the dialog")
	}
}

func TestModalGivesTheFocusBackToTheOpener(t *testing.T) {
	const fieldLabel = "Notes"
	text, name := ui.NewSignal(""), ui.NewSignal("")
	open := ui.NewSignal(false)
	tt := ui.NewTester(func() {
		ui.TextInputBase(text).Label(fieldLabel)
		Modal(open, "Rename", Options{}, func() {
			ui.TextInputBase(name).Label("New name").AutoFocus()
		})
	}, testWidth, testHeight)
	notes, _ := tt.AccessNamed(fieldLabel)
	tt.ClickAt(ui.Point{X: notes.Bounds.X + notes.Bounds.W/2, Y: notes.Bounds.Y + notes.Bounds.H/2})
	open.Set(true)
	tt.Frame()
	if !tt.Focused("New name") {
		t.Fatal("the dialog did not take the focus")
	}
	tt.Key(0, ui.KeyEscape)
	tt.Frame()
	if !tt.Focused(fieldLabel) {
		t.Fatal("Escape did not give the focus back to the field that had it")
	}
}
