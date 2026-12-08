package prefs

import (
	"path/filepath"
	"testing"

	"github.com/ZerGo0/editor/internal/command"
	"github.com/ZerGo0/editor/internal/keymap"
	"github.com/ZerGo0/editor/internal/session"
	"github.com/ZerGo0/editor/internal/settings"
	"github.com/egoist/mygo/ui"
)

const (
	stateTestKey       = "prefs.test"
	savedCategory      = 2
	savedSettingsQuery = "@modified font"
	savedKeysQuery     = "save"
)

func TestSettingsStateRoundTripsThroughMemento(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	dir := t.TempDir()
	newView := func() *SettingsView {
		user := settings.Load(filepath.Join(dir, "settings.json"))
		return NewSettingsView(user, settings.LoadFolder(filepath.Join(dir, "folder.json"), user), nil, nil)
	}
	v := newView()
	v.scope.Set(scopeFolder)
	v.category.Set(savedCategory)
	v.query.Set(savedSettingsQuery)
	v.modified.Set(true)
	m := session.NewMemento(nil)
	m.Track(stateTestKey, func() any { return v.State() })
	var got SettingsState
	if !session.NewMemento(m.Snapshot()).Load(stateTestKey, &got) {
		t.Fatal("no saved settings state")
	}
	restored := newView()
	restored.Restore(got)
	if restored.State() != v.State() {
		t.Fatalf("restored %+v, want %+v", restored.State(), v.State())
	}
}

func TestSettingsRestoreClampsBadValues(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	v := NewSettingsView(settings.Load(filepath.Join(t.TempDir(), "settings.json")), nil, nil, nil)
	v.Restore(SettingsState{Scope: scopeFolder, Category: len(settings.Categories) + 1})
	if v.scope.Peek() != scopeUser || v.category.Peek() != len(settings.Categories)-1 {
		t.Fatalf("scope %d, category %d", v.scope.Peek(), v.category.Peek())
	}
}

func TestKeysStateRoundTripsThroughMemento(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	newView := func() *KeysView {
		return NewKeysView(keymap.Load(filepath.Join(t.TempDir(), "keybindings.json")), command.NewRegistry(), nil)
	}
	v := newView()
	v.query.Set(savedKeysQuery)
	m := session.NewMemento(nil)
	m.Track(stateTestKey, func() any { return v.State() })
	var got KeysState
	if !session.NewMemento(m.Snapshot()).Load(stateTestKey, &got) {
		t.Fatal("no saved keys state")
	}
	restored := newView()
	restored.Restore(got)
	if restored.query.Peek() != savedKeysQuery {
		t.Fatalf("query %q, want %q", restored.query.Peek(), savedKeysQuery)
	}
}
