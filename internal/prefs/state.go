package prefs

import "github.com/ZerGo0/editor/internal/settings"

type SettingsState struct {
	Scope    int    `json:"scope,omitempty"`
	Category int    `json:"category,omitempty"`
	Query    string `json:"query,omitempty"`
	Modified bool   `json:"modified,omitempty"`
}

func (v *SettingsView) State() SettingsState {
	return SettingsState{Scope: v.scope.Peek(), Category: v.category.Peek(), Query: v.query.Peek(), Modified: v.modified.Peek()}
}

func (v *SettingsView) Restore(s SettingsState) {
	scope := scopeUser
	if s.Scope == scopeFolder && v.Folder != nil {
		scope = scopeFolder
	}
	v.scope.Set(scope)
	v.category.Set(min(max(s.Category, 0), len(settings.Categories)-1))
	v.query.Set(s.Query)
	v.modified.Set(s.Modified)
	v.drafts.Set(nil)
}

type KeysState struct {
	Query string `json:"query,omitempty"`
}

func (v *KeysView) State() KeysState {
	return KeysState{Query: v.query.Peek()}
}

func (v *KeysView) Restore(s KeysState) {
	v.query.Set(s.Query)
}
