package workspace

import (
	"maps"
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/keymap"
	"github.com/ZerGo0/editor/internal/keymap/when"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const plainTextLanguage = "plaintext"

type keyState struct {
	pending     *ui.Signal[keymap.Chord]
	code        codeKey
	stroke      keymap.Stroke
	deferred    func()
	swallowText bool
	textFocus   bool
	main        ui.Element
	cache       activeCache
}

type activeCache struct {
	keymap *keymap.Keymap
	ctx    when.Context
	active *keymap.Active
}

var escapeStroke = keymap.Stroke{Key: ui.KeyEscape}

func newPendingChord() *ui.Signal[keymap.Chord] {
	return ui.NewSignalFunc(keymap.Chord(nil), slices.Equal[keymap.Chord])
}

func (w *Workspace) mainKey(ev ui.KeyEvent) bool {
	return w.fireStroke(keymap.StrokeFor(ui.InputEvent{Kind: ui.InputKeyDown, Key: ev.Key, Physical: ev.Physical, Code: ev.Code, Mods: ev.Mods, Repeat: ev.Repeat}))
}

func (w *Workspace) fireStroke(s keymap.Stroke) bool {
	code := &w.keys.code
	if code.taken {
		return false
	}
	act := w.strokeAction(s)
	if act == nil {
		return false
	}
	code.taken = true
	if typesWithAlt(s) {
		w.keys.deferred = act
		return true
	}
	act()
	return true
}

func (w *Workspace) strokeAction(s keymap.Stroke) func() {
	km := w.env.Keys.Current
	active := w.activeKeys()
	if pending := w.keys.pending.Peek(); len(pending) > 0 {
		switch {
		case slices.Contains(active.Completions(pending[0]), s):
			chord := append(slices.Clone(pending), s)
			return func() { w.runChord(chord) }
		case s == escapeStroke:
			return func() { w.keys.pending.Set(nil) }
		}
		return nil
	}
	if slices.Contains(active.Prefixes(), s) {
		return func() { w.keys.pending.Set(keymap.Chord{s}) }
	}
	for _, b := range active.Singles() {
		if b.Chord[0] != s {
			continue
		}
		if _, ok := keymap.EditorCommand(b.Command); ok && !s.ByCode() && w.editorRunsItsKeys() && !w.explorerFocused() {
			continue
		}
		if ms, ok := km.MenuStroke(b.Command); ok && ms == s && w.env.Commands.InMenu(b.Command) {
			continue
		}
		return func() { w.run(b.Command) }
	}
	return nil
}

func (w *Workspace) editorRunsItsKeys() bool {
	t := w.focusedTab
	return t == nil || t.Editor == nil || t.Editor.Focused()
}

func (w *Workspace) activeKeys() *keymap.Active {
	km := w.env.Keys.Current
	ctx := w.whenContext()
	cache := &w.keys.cache
	if cache.keymap != km || cache.active == nil || !maps.Equal(cache.ctx, ctx) {
		*cache = activeCache{keymap: km, ctx: ctx, active: km.In(ctx)}
	}
	return cache.active
}

func (w *Workspace) whenContext() when.Context {
	c := w.windowContext()
	editorFocus := w.focusedTab != nil && w.focusedTab.Editor != nil
	editorText := editorFocus && w.focusedTab.Editor.Focused()
	if c != nil {
		w.keys.textFocus = c.FocusTakesText()
	}
	textFocus := w.keys.textFocus
	t := w.active.ActiveTab()
	providers := t != nil && w.hasSymbolProviders(t.Editor)
	peekOpen := w.referenceSearchVisible()
	diffActive, inDiff := w.diffContext()
	inEditorPart := !w.focus.side && !w.focus.panel
	inKeybindings := t != nil && t.Path == KeybindingsTab && inEditorPart
	groups := len(w.layout.Groups())
	ctx := maps.Clone(keymap.DefaultContext())
	for key, on := range map[string]bool{
		"editorTextFocus":           editorText,
		"editorFocus":               editorFocus,
		"findInputFocussed":         editorFocus && !editorText && textFocus,
		"textInputFocus":            textFocus,
		"inputFocus":                textFocus && !editorFocus,
		"sideBarFocus":              w.focus.side,
		"panelFocus":                w.focus.panel,
		"explorerViewletFocus":      w.focus.side && w.tools.side.Peek() == ExplorerView,
		"filesExplorerFocus":        w.focus.side && w.tools.side.Peek() == ExplorerView,
		"explorerResourceIsFolder":  w.selectionIsFolder(),
		"listFocus":                 w.focus.side && !textFocus,
		"editorIsOpen":              t != nil,
		"canNavigateBack":           w.canNavigate(true),
		"canNavigateForward":        w.canNavigate(false),
		"multipleEditorGroups":      groups > 1,
		"activeEditorIsPinned":      t != nil && t.Pinned,
		"inQuickOpen":               w.palette.IsOpen() || w.searchOpen(),
		"notificationCenterVisible": w.noteCenter.Peek(),
		"notificationToastsVisible": w.toastsVisible(),
		"sideBarVisible":            !w.sidebarHidden.Peek(),
		"reviewEditorActive":        w.activeReview() != nil,
		"textCompareEditorActive":   diffActive,
		"isInDiffEditor":            inDiff,

		"editorHasDefinitionProvider":     providers,
		"editorHasReferenceProvider":      providers,
		"editorHasImplementationProvider": providers,
		"editorHasTypeDefinitionProvider": providers,
		"referenceSearchVisible":          peekOpen,
		"hasSearchResult":                 !peekOpen,
		"inKeybindings":                   inKeybindings,
		"inKeybindingsSearch":             inKeybindings && w.keysView.SearchFocused(),
		"inSettingsEditor":                t != nil && t.Path == SettingsTab && inEditorPart,
		"breadcrumbsPossible":             t != nil && onDisk(t.Path),
		"editorPartMultipleEditorGroups":  groups > 1,
		"editorPartMaximizedEditorGroup":  w.maxGroup != nil,
	} {
		ctx[key] = on
	}
	ctx["editorLangId"] = w.languageID(t)
	ctx["resourceScheme"], ctx["isInDiffRightEditor"] = w.resourceScheme(t)
	return ctx
}

func (w *Workspace) languageID(t *layout.Tab) string {
	if t == nil || t.Editor == nil {
		return ""
	}
	lang := t.Editor.Buffer.Language()
	if lang == nil {
		return plainTextLanguage
	}
	return strings.ReplaceAll(strings.ToLower(lang.Name), " ", "")
}

func (w *Workspace) runChord(chord keymap.Chord) {
	w.keys.pending.Set(nil)
	b, ok := w.env.Keys.Current.Resolve(chord, w.whenContext())
	if !ok {
		b, ok = w.env.Keys.Current.Lookup(chord)
	}
	if !ok {
		w.setNotice("The key combination " + chord.Label() + " is not a command.")
		return
	}
	w.run(b.Command)
}

func (w *Workspace) editorStroke(ev editor.InputEvent) keymap.Stroke {
	if s := w.keys.stroke; s.Key == ev.Key && s.Code == ev.Code && s.Mods == ev.Mods {
		return s
	}
	return keymap.StrokeFor(ui.InputEvent{Kind: ui.InputKeyDown, Key: ev.Key, Code: ev.Code, Mods: ev.Mods})
}

func (w *Workspace) editorInput(ev editor.InputEvent) bool {
	pending := w.keys.pending.Peek()
	switch {
	case ev.Kind == editor.InputKeyDown && ev.Key == ui.KeyEscape && w.referenceSearchVisible():
		w.peek.view.Dismiss()
		return true
	case ev.Kind == editor.InputText && w.keys.swallowText:
		w.keys.swallowText = false
		return true
	case ev.Kind != editor.InputKeyDown || len(pending) == 0 || ev.Key == ui.KeyUnknown:
		return false
	case ev.Key == ui.KeyEscape && ev.Mods == 0:
		w.keys.pending.Set(nil)
		return true
	}
	w.keys.swallowText = true
	w.keys.code.taken = true
	w.runChord(append(slices.Clone(pending), w.editorStroke(ev)))
	return true
}

func (w *Workspace) run(id string) {
	w.update(func() { w.env.Commands.Run(id, w.win) })
}

func (w *Workspace) chordHint() string {
	pending := w.keys.pending.Get()
	if len(pending) == 0 {
		return ""
	}
	return "(" + pending.Label() + ") was pressed. Waiting for the second key of the chord..."
}
