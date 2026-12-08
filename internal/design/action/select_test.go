package action

import (
	"fmt"
	"testing"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	manyOptions    = 300
	shortWindowH   = 300
	branchLabel    = "Branch"
	selectButtonID = "picker"
)

func TestSelectPopupScrollsInsideTheWindow(t *testing.T) {
	options := make([]Option[int], manyOptions)
	for i := range options {
		options[i] = Option[int]{Value: i, Label: fmt.Sprintf("branch-%d", i)}
	}
	choice := ui.NewSignal(0)
	tt := ui.NewTester(func() {
		ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() { Select(branchLabel, choice, options, SelectOptions{}) })
	}, testWidth, shortWindowH)
	tt.Key(0, ui.KeyTab)
	tt.Key(0, ui.KeyDown)
	tt.Frame()
	popup, ok := tt.AccessByRole(ui.RoleList, "")
	if !ok {
		t.Fatal("the popup did not open")
	}
	if popup.Bounds.Y < 0 || popup.Bounds.Y+popup.Bounds.H > shortWindowH {
		t.Fatalf("the popup is at %+v, outside the %d px window", popup.Bounds, shortWindowH)
	}
	tt.Key(0, ui.KeyEnd)
	tt.Frame()
	last, ok := tt.Find(options[manyOptions-1].Label)
	if !ok {
		t.Fatal("the last option is not built")
	}
	if last.Y < popup.Bounds.Y || last.Y+last.H > popup.Bounds.Y+popup.Bounds.H {
		t.Fatalf("End highlights the last option at %+v, outside the popup %+v", last, popup.Bounds)
	}
	tt.Key(0, ui.KeyEnter)
	if choice.Peek() != manyOptions-1 {
		t.Fatalf("choice = %d, want the last option", choice)
	}
}

func TestSelectButtonLooksLikeASelectAndClicks(t *testing.T) {
	clicked := false
	tt := ui.NewTester(func() {
		SelectButton(branchLabel, "main", SelectOptions{ID: selectButtonID}).OnClick(func() {
			clicked = true
		})
	}, testWidth, testHeight)
	info, ok := tt.AccessByRole(ui.RolePopUpButton, branchLabel)
	if !ok {
		t.Fatal("no pop-up button")
	}
	if info.Value != "main" {
		t.Fatalf("value = %q, want the shown choice", info.Value)
	}
	tt.Key(0, ui.KeyTab)
	tt.Key(0, ui.KeySpace)
	if !clicked {
		t.Fatal("Space does not press the button")
	}
}
