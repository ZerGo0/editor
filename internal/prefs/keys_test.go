package prefs

import (
	"path/filepath"
	"testing"

	"github.com/ZerGo0/editor/internal/command"
	"github.com/ZerGo0/editor/internal/keymap"
	"github.com/egoist/mygo"
	"github.com/egoist/mygo/ui"
)

const (
	testCommandID    = "test.command"
	testCommandTitle = "Test Command"
	testViewWidth    = 900
	testViewHeight   = 500
)

func newKeysView(t *testing.T) *KeysView {
	t.Helper()
	reg := command.NewRegistry()
	reg.Add(&command.Command{ID: testCommandID, Title: testCommandTitle, Run: func(*mygo.Window) {}})
	return NewKeysView(keymap.Load(filepath.Join(t.TempDir(), "keybindings.json")), reg, func() {})
}

func newKeysBed(t *testing.T) (*KeysView, *ui.Tester) {
	t.Helper()
	v := newKeysView(t)
	tt := ui.NewTester(v.View, testViewWidth, testViewHeight)
	tt.Frame()
	if u := tt.Untracked(); len(u) > 0 {
		t.Fatalf("untracked reads: %v", u)
	}
	return v, tt
}

func TestKeybindingsKeepTheCommandColumnWhenNarrow(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	v := newKeysView(t)
	tt := ui.NewTester(v.View, narrowViewWidth, testViewHeight)
	tt.Frame()
	tt.Frame()
	if !tt.HasText("Command") || !tt.HasText("Keybinding") {
		t.Fatalf("header = %v", tt.Texts())
	}
	if tt.HasText("When") {
		t.Fatalf("the When column stays in a narrow view: %v", tt.Texts())
	}
	if _, ok := tt.AccessByRole(ui.RoleButton, keysJSONOpen); !ok {
		t.Fatal("no JSON button")
	}
	if got := v.columns(); got.when {
		t.Fatalf("columns = %+v", got)
	}
}

func focusedRole(tt *ui.Tester) (ui.AccessRole, bool) {
	for _, a := range tt.AccessAll() {
		if a.Focused {
			return a.Role, true
		}
	}
	return ui.RoleNone, false
}

func TestKeybindingRecorderTakesTheFocusAndReturnsItOnEscape(t *testing.T) {
	v, tt := newKeysBed(t)
	v.list.Focus()
	tt.Frame()
	before, ok := focusedRole(tt)
	if !ok {
		t.Fatal("the list took no focus")
	}
	v.record(keyRow{cmd: v.Commands.Get(testCommandID)})
	tt.Frame()
	dialog, ok := tt.AccessByRole(ui.RoleDialog, "Press the keys for "+testCommandTitle)
	if !ok {
		t.Fatal("no recorder dialog")
	}
	if got, _ := focusedRole(tt); got == before {
		t.Fatalf("focus stayed on role %v; the recorder did not take it (dialog %v)", got, dialog.Bounds)
	}
	tt.Key(0, ui.KeyEscape)
	tt.Frame()
	if v.rec.open.Peek() {
		t.Fatal("Escape left the recorder open")
	}
	if got, _ := focusedRole(tt); got != before {
		t.Fatalf("focus is on role %v after Escape, want %v", got, before)
	}
}

func TestKeybindingRecorderStaysOpenWhenTheWindowDeactivates(t *testing.T) {
	v, tt := newKeysBed(t)
	v.record(keyRow{cmd: v.Commands.Get(testCommandID)})
	tt.Frame()
	tt.SetWindowActive(false)
	tt.Frame()
	if !v.rec.open.Peek() {
		t.Fatal("the modal recorder closed on blur")
	}
}

func TestKeybindingRecorderSavesTheChordOnEnter(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	v, tt := newKeysBed(t)
	v.record(keyRow{cmd: v.Commands.Get(testCommandID)})
	tt.Frame()
	tt.Key(ui.Ctrl, ui.KeyJ)
	tt.Key(0, ui.KeyEnter)
	if v.rec.open.Peek() {
		t.Fatal("Enter left the recorder open")
	}
	want := keymap.Chord{{Mods: ui.Ctrl, Key: ui.KeyJ}}
	if len(v.Keys.User) != 1 || v.Keys.User[0].Command != testCommandID || v.Keys.User[0].Key != want.String() {
		t.Fatalf("user keybindings = %+v, want %s for %s", v.Keys.User, want, testCommandID)
	}
	if !tt.HasText(sourceUser) {
		t.Fatalf("the table does not show the new user keybinding: %v", tt.Texts())
	}
}

func TestRecordKeysTypesTheChordIntoTheSearch(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	v, tt := newKeysBed(t)
	v.ToggleRecordKeys()
	tt.Frame()
	tt.Key(ui.Ctrl, ui.KeyJ)
	want := keymap.Chord{{Mods: ui.Ctrl, Key: ui.KeyJ}}.String()
	if got := v.query.Peek(); got != want {
		t.Fatalf("query = %q, want %q", got, want)
	}
	tt.Key(0, ui.KeyEscape)
	if v.recordKeys.Peek() || v.query.Peek() != want {
		t.Fatalf("Escape: recording %v, query %q", v.recordKeys.Peek(), v.query.Peek())
	}
}
