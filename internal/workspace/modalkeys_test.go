package workspace

import (
	"slices"
	"testing"

	"github.com/ZerGo0/editor/internal/keymap"
	"github.com/ZerGo0/editor/internal/session"
	"github.com/egoist/mygo/ui"
)

func TestModalShortcutsLeaveChordEndingsToTyping(t *testing.T) {
	t.Parallel()
	w, _ := stateWorkspace(t, session.Project{})
	closeGroup := keymap.Stroke{Key: ui.KeyW}
	if _, ok := w.env.Keys.Current.Lookup(keymap.Chord{{Mods: ui.Cmd, Key: ui.KeyK}, closeGroup}); !ok {
		t.Fatal("the default keymap has no Cmd+K W")
	}
	idle := w.modalStrokes(modalShortcuts{keymap: w.env.Keys.Current})
	for _, s := range idle {
		if s.Mods == 0 && typesCharacter(s) {
			t.Errorf("a dialog takes %v, which types text, while no chord is pending", s)
		}
	}
	if pending := w.modalStrokes(modalShortcuts{keymap: w.env.Keys.Current, pending: true}); !slices.Contains(pending, closeGroup) {
		t.Errorf("a dialog does not take W after Cmd+K: %v", pending)
	}
}
