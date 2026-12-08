package feedback

import (
	"testing"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
)

const toastTestWidth = 420

func toastTester(o ToastOptions, height float32, focus *ui.Signal[bool]) *ui.Tester {
	return ui.NewTester(func() {
		ToastHost(ToastHostOptions{Focus: focus})
		Toast(o)
	}, toastTestWidth, height)
}

func titleText(t *testing.T, tt *ui.Tester, title string) ui.Rect {
	t.Helper()
	text, ok := tt.AccessByRole(ui.RoleText, title)
	if !ok {
		t.Fatalf("texts %q", tt.Texts())
	}
	return text.Bounds
}

func titleAndAction(t *testing.T, title, label string) (ui.Rect, ui.AccessInfo) {
	t.Helper()
	tt := toastTester(ToastOptions{ID: "discard", Title: title, Action: label}, 160, nil)
	text := titleText(t, tt, title)
	button, ok := tt.AccessNamed(label)
	if !ok {
		t.Fatal("no action button")
	}
	return text, button
}

func TestToastKeepsAShortActionOnTheTitleRow(t *testing.T) {
	text, button := titleAndAction(t, "Review discarded", "Undo")
	if button.Bounds.Y+button.Bounds.H/2 > text.Y+text.H {
		t.Fatalf("action at y %.2f is below the title at y %.2f", button.Bounds.Y, text.Y)
	}
}

func TestToastPutsALongActionBelowTheTitle(t *testing.T) {
	text, button := titleAndAction(t, "Review discarded for this session", "Open the review again")
	if button.Bounds.Y < text.Y+text.H {
		t.Fatalf("action at y %.2f shares the row of the title at y %.2f", button.Bounds.Y, text.Y)
	}
}

func TestToastTitleCentresOnCloseButton(t *testing.T) {
	const title = "Pulled main"
	tt := toastTester(ToastOptions{ID: "pull", Title: title}, 120, nil)
	text := titleText(t, tt, title)
	closeButton, ok := tt.AccessNamed(closeToastLabel)
	if !ok {
		t.Fatal("no close button")
	}
	textMid := text.Y + text.H/2
	closeMid := closeButton.Bounds.Y + closeButton.Bounds.H/2
	if d := textMid - closeMid; d > 1 || d < -1 {
		t.Fatalf("title centre y %.2f, close button centre y %.2f", textMid, closeMid)
	}
}

func TestToastShowsASecondaryActionThatClosesIt(t *testing.T) {
	const title, primary, secondary = "Cannot save a.txt", "Save As...", "Show in Finder"
	ran := false
	tt := toastTester(ToastOptions{ID: "save", Title: title, Action: primary, Secondary: secondary, OnSecondary: func() { ran = true }, Sticky: true}, 200, nil)
	if _, ok := tt.AccessNamed(primary); !ok {
		t.Fatal("no primary action")
	}
	tt.Click(secondary)
	if !ran {
		t.Fatal("the secondary action did not run")
	}
	if _, ok := tt.Find(title); ok {
		t.Fatal("the toast stays after its secondary action")
	}
}

func TestToastHostFocusesTheNewestToastAction(t *testing.T) {
	focus := ui.NewSignal(false)
	tt := toastTester(ToastOptions{ID: "discard", Title: "Review discarded", Action: "Undo", Sticky: true}, 160, focus)
	focus.Set(true)
	tt.Frame()
	if !tt.Focused("Undo") {
		t.Fatal("the toast action does not have the focus")
	}
	if focus.Peek() {
		t.Fatal("the focus request stays set")
	}
}

func TestToastTimeoutFollowsTheTone(t *testing.T) {
	if toastTimeout(token.ToneInfo) >= toastTimeout(token.ToneWarning) || toastTimeout(token.ToneWarning) >= toastTimeout(token.ToneError) {
		t.Fatal("errors must show longer than warnings, and warnings longer than info")
	}
}
