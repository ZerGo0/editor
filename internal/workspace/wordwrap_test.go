package workspace

import (
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/ZerGo0/editor/internal/command"
	"github.com/ZerGo0/editor/internal/session"
	"github.com/ZerGo0/editor/internal/settings"
	"github.com/ZerGo0/editor/internal/testutil"
	"github.com/egoist/mygo"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	toggleWordWrapID = "editor.action.toggleWordWrap"
	wrapFile         = "long.txt"
	otherWrapFile    = "other.txt"
	wrapLineRepeats  = 200
	wrapFramesAfter  = 5
)

var wrapText = strings.Repeat("word ", wrapLineRepeats) + "\nshort\nmore\nend\n"

func newWrapWorkspace(t *testing.T, set map[string]any) *Workspace {
	t.Helper()
	env := newTestEnv(t)
	for key, value := range set {
		if err := env.Settings.Set(key, value); err != nil {
			t.Fatal(err)
		}
	}
	var w *Workspace
	env.Commands.Add(&command.Command{ID: toggleWordWrapID, Title: "Toggle Word Wrap", Run: func(*mygo.Window) { w.RunEditor(editor.ToggleSoftWrap) }})
	root := t.TempDir()
	testutil.WriteFiles(t, root, map[string]string{wrapFile: wrapText, otherWrapFile: wrapText})
	w = newTestWorkspace(t, root, env, session.Project{})
	return w
}

func frames(tt *ui.Tester, n int) {
	for range n {
		tt.Frame()
	}
}

func editorWraps(st *editor.State) bool {
	return st.LineTop(1)-st.LineTop(0) > st.LineTop(2)-st.LineTop(1)
}

func diffWraps(d *editor.DiffState) bool {
	sides := []editor.DiffSide{editor.DiffNew}
	if d.Layout == editor.DiffSplit {
		sides = append(sides, editor.DiffOld)
	}
	for _, s := range sides {
		if d.LineTop(s, 1)-d.LineTop(s, 0) <= d.LineTop(s, 2)-d.LineTop(s, 1) {
			return false
		}
	}
	return true
}

func openWrapEditor(t *testing.T, set map[string]any) (*Workspace, *ui.Tester, *editor.State) {
	t.Helper()
	w := newWrapWorkspace(t, set)
	tt := ui.NewTester(w.View, testWideW, testViewH)
	frames(tt, 2)
	tab, _ := openTab(t, w, filepath.Join(w.Root, wrapFile))
	w.focusTab.Set(tab)
	frames(tt, wrapFramesAfter)
	return w, tt, tab.Editor
}

func newWrapDiff(w *Workspace, layout editor.DiffLayout, fit bool) (*editor.DiffState, *ui.Tester) {
	return newWrapDiffOf(w, wrapFile, layout, fit)
}

func diffTabPath(file string) string { return virtualPrefix + "diff/" + file }

func activateDiff(w *Workspace, file string) {
	p := diffTabPath(file)
	w.virtual[p] = &virtualTab{title: file, view: func() {}}
	w.OpenFile(p, false, true)
}

func newWrapDiffOf(w *Workspace, file string, layout editor.DiffLayout, fit bool) (*editor.DiffState, *ui.Tester) {
	d := &editor.DiffState{Old: editor.NewBuffer(wrapText), New: editor.NewBuffer(strings.Replace(wrapText, "end", "END", 1)), Layout: layout, FitContent: fit}
	tt := ui.NewTester(func() {
		w.registerModalShortcuts()
		ui.Current().Root().ObserveInput(w.observeInput)
		ui.Watch(w.config.Get, func(int, int) {
			w.mountTab = diffTabPath(file)
			defer func() { w.mountTab = "" }()
			w.ConfigureDiff(d, filepath.Join(w.Root, file))
			d.Refresh()
		})
		editor.DiffView(d).Style(style.Grow(1), style.Width(style.Fill))
	}, testWideW, testViewH)
	frames(tt, wrapFramesAfter)
	return d, tt
}

func TestEditorWrapFollowsTheSetting(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	for mode, want := range map[string]bool{settings.WrapOff: false, settings.WrapOn: true, settings.WrapColumn: true, settings.WrapBounded: true} {
		_, _, st := openWrapEditor(t, map[string]any{settings.WordWrap: mode})
		if got := editorWraps(st); got != want {
			t.Errorf("editor.wordWrap %q wraps %v, want %v", mode, got, want)
		}
	}
}

func TestWrapColumnWrapsNarrowerThanTheEditor(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	_, _, wide := openWrapEditor(t, map[string]any{settings.WordWrap: settings.WrapOn})
	_, _, narrow := openWrapEditor(t, map[string]any{settings.WordWrap: settings.WrapBounded, settings.WordWrapColumn: 20})
	if narrow.LineTop(1) <= wide.LineTop(1) {
		t.Fatalf("bounded at 20 columns is %v high, wrapping at the width is %v", narrow.LineTop(1), wide.LineTop(1))
	}
}

func TestAltZTogglesTheEditorAndStaysToggled(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	for _, start := range []string{settings.WrapOff, settings.WrapOn} {
		w, tt, st := openWrapEditor(t, map[string]any{settings.WordWrap: start})
		before := editorWraps(st)
		tt.Key(ui.Alt, ui.KeyZ)
		w.runPendingUpdates()
		frames(tt, wrapFramesAfter)
		if got := editorWraps(st); got == before {
			t.Fatalf("Alt+Z left wrap at %v from %q", got, start)
		}
		frames(tt, wrapFramesAfter)
		if got := editorWraps(st); got == before {
			t.Fatalf("wrap went back to %v from %q on later frames", got, start)
		}
		tt.Key(ui.Alt, ui.KeyZ)
		w.runPendingUpdates()
		frames(tt, wrapFramesAfter)
		if got := editorWraps(st); got != before {
			t.Fatalf("a second Alt+Z left wrap at %v from %q", got, start)
		}
	}
}

func TestAltZKeepsTheSelection(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	w, tt, st := openWrapEditor(t, nil)
	st.Select(2, 7)
	want := st.Selections()
	toggleWrap(w, tt)
	if got := st.Selections(); !slices.Equal(got, want) {
		t.Fatalf("Alt+Z changed the selections from %v to %v", want, got)
	}
}

func TestSecondAltZGoesBackToTheSetting(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	w, tt, st := openWrapEditor(t, nil)
	toggleWrap(w, tt)
	toggleWrap(w, tt)
	if _, ok := w.wrapOverrides[filepath.Join(w.Root, wrapFile)]; ok {
		t.Fatal("a second Alt+Z kept an override, want the file back on the setting")
	}
	if err := w.env.Settings.Set(settings.WordWrap, settings.WrapOn); err != nil {
		t.Fatal(err)
	}
	w.SettingsChanged()
	frames(tt, wrapFramesAfter)
	if !editorWraps(st) {
		t.Fatal("after two Alt+Z the file does not follow editor.wordWrap")
	}
}

func TestDiffWrapFollowsTheSettings(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	cases := []struct {
		name string
		set  map[string]any
		want bool
	}{
		{"inherits off", map[string]any{}, false},
		{"inherits on", map[string]any{settings.WordWrap: settings.WrapOn}, true},
		{"diff on over editor off", map[string]any{settings.DiffWordWrap: settings.WrapOn}, true},
		{"diff off over editor on", map[string]any{settings.WordWrap: settings.WrapOn, settings.DiffWordWrap: settings.WrapOff}, false},
	}
	layouts := map[string]editor.DiffLayout{"split": editor.DiffSplit, "unified": editor.DiffUnified}
	for _, c := range cases {
		for name, layout := range layouts {
			for _, fit := range []bool{false, true} {
				d, _ := newWrapDiff(newWrapWorkspace(t, c.set), layout, fit)
				if got := diffWraps(d); got != c.want {
					t.Errorf("%s, %s, fit %v: wraps %v, want %v", c.name, name, fit, got, c.want)
				}
			}
		}
	}
}

func TestAltZTogglesADiffAndStaysToggled(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	layouts := map[string]editor.DiffLayout{"split": editor.DiffSplit, "unified": editor.DiffUnified}
	for name, layout := range layouts {
		for _, fit := range []bool{false, true} {
			w := newWrapWorkspace(t, nil)
			activateDiff(w, wrapFile)
			d, tt := newWrapDiff(w, layout, fit)
			d.Focus()
			frames(tt, wrapFramesAfter)
			if diffWraps(d) {
				t.Fatalf("%s fit %v wraps before the toggle", name, fit)
			}
			tt.Key(ui.Alt, ui.KeyZ)
			w.runPendingUpdates()
			frames(tt, wrapFramesAfter)
			if !diffWraps(d) {
				t.Fatalf("%s fit %v: Alt+Z did not wrap the diff", name, fit)
			}
			frames(tt, wrapFramesAfter)
			if !diffWraps(d) {
				t.Fatalf("%s fit %v: the diff unwrapped on later frames", name, fit)
			}
		}
	}
}

func toggleWrap(w *Workspace, tt *ui.Tester) {
	tt.Key(ui.Alt, ui.KeyZ)
	w.runPendingUpdates()
	frames(tt, wrapFramesAfter)
}

func TestAltZWrapsOnlyTheFocusedFile(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	w, tt, first := openWrapEditor(t, nil)
	toggleWrap(w, tt)
	if !editorWraps(first) {
		t.Fatal("Alt+Z did not wrap the focused file")
	}
	second, _ := openTab(t, w, filepath.Join(w.Root, otherWrapFile))
	w.focusTab.Set(second)
	frames(tt, wrapFramesAfter)
	if editorWraps(second.Editor) {
		t.Fatal("Alt+Z in one file wrapped another file")
	}
	toggleWrap(w, tt)
	if !editorWraps(second.Editor) {
		t.Fatal("Alt+Z did not wrap the second file")
	}
	w.OpenFile(filepath.Join(w.Root, wrapFile), false, true)
	frames(tt, wrapFramesAfter)
	if !editorWraps(first) {
		t.Fatal("the first file lost its wrap override")
	}
}

func TestWrapOverrideFollowsTheFileIntoADiffAndEndsWhenItCloses(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	w, tt, st := openWrapEditor(t, nil)
	toggleWrap(w, tt)
	if !editorWraps(st) {
		t.Fatal("Alt+Z did not wrap the file")
	}
	same, _ := newWrapDiffOf(w, wrapFile, editor.DiffSplit, false)
	other, _ := newWrapDiffOf(w, otherWrapFile, editor.DiffSplit, false)
	if !diffWraps(same) {
		t.Error("a diff of the toggled file does not wrap on both sides")
	}
	if diffWraps(other) {
		t.Error("a diff of another file wraps")
	}
	w.CloseActiveTab()
	w.dropUnused()
	if _, ok := w.wrapOverrides[filepath.Join(w.Root, wrapFile)]; ok {
		t.Fatal("the override outlived the closed file")
	}
}

func TestAltZInADiffWrapsOnlyThatFile(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	w := newWrapWorkspace(t, nil)
	activateDiff(w, wrapFile)
	d, tt := newWrapDiffOf(w, wrapFile, editor.DiffSplit, false)
	other, _ := newWrapDiffOf(w, otherWrapFile, editor.DiffSplit, false)
	d.Focus()
	frames(tt, wrapFramesAfter)
	toggleWrap(w, tt)
	if !diffWraps(d) {
		t.Fatal("Alt+Z did not wrap both sides of the diff")
	}
	if diffWraps(other) {
		t.Fatal("Alt+Z wrapped a diff of another file")
	}
}

func TestViewStateFollowsTheFocusedFileAndIsPublishedOnChange(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	w, tt, _ := openWrapEditor(t, nil)
	var published []ViewState
	w.OnViewState = func(s ViewState) { published = append(published, s) }
	toggleWrap(w, tt)
	w.publishViewState()
	w.publishViewState()
	if !w.ViewState().WordWrap || len(published) != 1 || !published[0].WordWrap {
		t.Fatalf("after Alt+Z state %v, published %v", w.ViewState(), published)
	}
	openTab(t, w, filepath.Join(w.Root, otherWrapFile))
	w.publishViewState()
	if w.ViewState().WordWrap || len(published) != 2 || published[1].WordWrap {
		t.Fatalf("on the other file state %v, published %v", w.ViewState(), published)
	}
}

func TestToggleWordWrapInAMultiFileDiffWrapsEveryFileOfTheTab(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	w := newWrapWorkspace(t, nil)
	tt := ui.NewTester(w.View, testWideW, testViewH)
	frames(tt, 2)
	newDiff := func() *editor.DiffState {
		return &editor.DiffState{Old: editor.NewBuffer(wrapText), New: editor.NewBuffer(strings.Replace(wrapText, "end", "END", 1)), Layout: editor.DiffSplit, FitContent: true}
	}
	first, second := newDiff(), newDiff()
	w.OpenView("changes", "Changes", func() {
		ui.Column().Style(style.Width(style.Fill), style.Height(style.Fill)).Children(func() {
			w.ConfigureDiff(first, filepath.Join(w.Root, wrapFile))
			editor.DiffView(first).Key("first").Style(style.Width(style.Fill))
			w.ConfigureDiff(second, filepath.Join(w.Root, otherWrapFile))
			editor.DiffView(second).Key("second").Style(style.Width(style.Fill))
		})
	})
	frames(tt, wrapFramesAfter)
	if diffWraps(first) || diffWraps(second) {
		t.Fatal("the diffs wrap before the toggle")
	}
	w.RunEditor(editor.ToggleSoftWrap)
	frames(tt, wrapFramesAfter)
	if !diffWraps(first) || !diffWraps(second) {
		t.Fatalf("after the toggle: first wraps %v, second wraps %v, want both", diffWraps(first), diffWraps(second))
	}
	if !w.ViewState().WordWrap {
		t.Error("View > Word Wrap is not checked for the wrapped tab")
	}
	w.RunEditor(editor.ToggleSoftWrap)
	frames(tt, wrapFramesAfter)
	if diffWraps(first) || diffWraps(second) {
		t.Fatal("a second toggle did not unwrap the tab")
	}
}
