package history

import (
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/ZerGo0/editor/internal/ghshared/ghtest"
	"github.com/ZerGo0/editor/internal/testutil"
	"github.com/egoist/mygo"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	testWidth   = 900
	testHeight  = 500
	waitTimeout = 5 * time.Second
	waitStep    = 2 * time.Millisecond
	oldText     = "old text\n"
	currentText = "current text\n"
)

type env struct {
	t     *testing.T
	host  *ghtest.FakeHost
	store *Store
	ui    *UI
	path  string
	root  string
	tt    *ui.Tester
}

func newEnv(t *testing.T) *env {
	t.Helper()
	root := t.TempDir()
	store, _ := openTest(t, Limits{})
	store.now = time.Now
	h := ghtest.NewFakeHost(root, "")
	e := &env{t: t, host: h, store: store, ui: NewUI(h, store), path: filepath.Join(root, "a.txt"), root: root}
	e.ui.confirm = func(*mygo.Window, string, time.Time) bool { return true }
	e.ui.copyText = func(string) {}
	h.Path = e.path
	return e
}

func (e *env) show() {
	e.t.Helper()
	e.ui.ShowHistory(e.path)
	view := e.host.Views[ViewPrefix+e.path]
	if view == nil {
		e.t.Fatal("no view opened")
	}
	e.tt = ui.NewTester(view, testWidth, testHeight)
}

func (e *env) submit(value string) error {
	e.t.Helper()
	asks := e.host.Asks
	return asks[len(asks)-1].Submit(value)
}

func (e *env) waitFor(what string, cond func() bool) {
	e.t.Helper()
	deadline := time.Now().Add(waitTimeout)
	for {
		e.host.Flush()
		if e.tt != nil {
			e.tt.Frame()
		}
		if cond() {
			return
		}
		if time.Now().After(deadline) {
			e.t.Fatalf("timed out waiting for %s; texts %q", what, e.tt.Texts())
		}
		time.Sleep(waitStep)
	}
}

func (e *env) waitLabel(label string) {
	e.t.Helper()
	e.waitFor("version labelled "+label, func() bool {
		vs, _ := e.store.Versions(e.root, e.path)
		for _, v := range vs {
			if v.Label == label {
				return true
			}
		}
		return false
	})
}

func (e *env) waitReady() {
	e.t.Helper()
	e.waitFor("revert enabled", func() bool {
		a, ok := e.tt.AccessByRole(ui.RoleButton, revertLabel)
		return ok && !a.Disabled
	})
}

func (e *env) seed(texts ...string) {
	e.t.Helper()
	for _, s := range texts {
		if err := e.store.Record(e.root, e.path, []byte(s), ""); err != nil {
			e.t.Fatal(err)
		}
	}
}

func TestEmptyState(t *testing.T) {
	e := newEnv(t)
	testutil.WriteFile(e.t, e.path, currentText)
	e.show()
	e.waitFor("empty text", e.showsEmptyHistory)
}

func (e *env) showsEmptyHistory() bool {
	return e.tt.HasText("No history yet") && e.tt.HasText(emptyMessage)
}

func TestLoadingShowsSpinner(t *testing.T) {
	e := newEnv(t)
	e.show()
	if !e.tt.HasText("Loading history...") {
		t.Errorf("no loading state: %q", e.tt.Texts())
	}
}

func TestListsVersionsAndEnablesActions(t *testing.T) {
	e := newEnv(t)
	e.seed(oldText, "middle\n")
	testutil.WriteFile(e.t, e.path, currentText)
	e.show()
	e.waitReady()
	for _, name := range []string{revertLabel, "Copy", "Put Label..."} {
		if _, ok := e.tt.AccessByRole(ui.RoleButton, name); !ok {
			t.Errorf("no %q button", name)
		}
	}
	if !e.tt.HasText("just now  7 B") && !e.tt.HasText("just now  9 B") {
		t.Errorf("version rows missing: %q", e.tt.Texts())
	}
	if u := e.tt.Untracked(); len(u) != 0 {
		t.Errorf("untracked reads %v", u)
	}
	if st := e.tt.StaticEffects(); len(st) != 0 {
		t.Errorf("static effects %v", st)
	}
}

func TestSelectingOlderVersionLoadsIt(t *testing.T) {
	e := newEnv(t)
	e.seed(oldText, "middle\n")
	testutil.WriteFile(e.t, e.path, currentText)
	e.show()
	e.waitReady()
	if err := e.tt.Click("just now  9 B"); err != nil {
		t.Fatal(err)
	}
	e.waitFor("older version loaded", func() bool { return e.ui.pages[e.path].oldText == oldText })
}

func TestRevertWritesFileAtomically(t *testing.T) {
	e := newEnv(t)
	e.seed(oldText)
	testutil.WriteFile(e.t, e.path, currentText)
	e.show()
	e.waitReady()
	if err := e.tt.Click(revertLabel); err != nil {
		t.Fatal(err)
	}
	e.waitFor("file reverted", func() bool {
		b, _ := os.ReadFile(e.path)
		return string(b) == oldText
	})
	e.waitLabel(beforeRevertLabel)
	e.waitLabel(revertedLabel)
}

func TestRevertWritesOpenBufferSoUndoWorks(t *testing.T) {
	e := newEnv(t)
	e.seed(oldText)
	buf := editor.NewBuffer(currentText)
	e.host.Buffers[e.path] = buf
	e.show()
	e.waitReady()
	if err := e.tt.Click(revertLabel); err != nil {
		t.Fatal(err)
	}
	e.waitFor("buffer reverted", func() bool { return buf.String() == oldText })
	if !buf.Undo() || buf.String() != currentText {
		t.Errorf("undo gave %q", buf.String())
	}
	e.waitLabel(beforeRevertLabel)
}

func TestRevertCancelledChangesNothing(t *testing.T) {
	e := newEnv(t)
	e.seed(oldText)
	testutil.WriteFile(e.t, e.path, currentText)
	asked := make(chan struct{}, 1)
	e.ui.confirm = func(*mygo.Window, string, time.Time) bool { asked <- struct{}{}; return false }
	e.show()
	e.waitReady()
	if err := e.tt.Click(revertLabel); err != nil {
		t.Fatal(err)
	}
	select {
	case <-asked:
	case <-time.After(waitTimeout):
		t.Fatal("no confirmation")
	}
	e.host.Flush()
	if b, _ := os.ReadFile(e.path); string(b) != currentText {
		t.Errorf("file changed to %q", b)
	}
}

func TestCopyUsesVersionText(t *testing.T) {
	e := newEnv(t)
	e.seed(oldText)
	testutil.WriteFile(e.t, e.path, currentText)
	var copied string
	e.ui.copyText = func(s string) { copied = s }
	e.show()
	e.waitReady()
	if err := e.tt.Click("Copy"); err != nil {
		t.Fatal(err)
	}
	if copied != oldText {
		t.Errorf("copied %q", copied)
	}
}

func TestPutLabelRecordsCurrentText(t *testing.T) {
	e := newEnv(t)
	testutil.WriteFile(e.t, e.path, currentText)
	if !e.ui.Run(ActionPutLabel) || len(e.host.Asks) == 0 {
		t.Fatal("no prompt")
	}
	if err := e.submit(""); err == nil {
		t.Error("empty label accepted")
	}
	if err := e.submit("Before refactor"); err != nil {
		t.Fatal(err)
	}
	e.waitFor("label stored", func() bool {
		vs, _ := e.store.Versions(e.root, e.path)
		return len(vs) == 1 && vs[0].Label == "Before refactor"
	})
}

func TestPutLabelUsesOpenBuffer(t *testing.T) {
	e := newEnv(t)
	e.host.Buffers[e.path] = editor.NewBuffer("unsaved\n")
	e.ui.PutLabel(e.path)
	if err := e.submit("Draft"); err != nil {
		t.Fatal(err)
	}
	e.waitFor("label stored", func() bool {
		vs, _ := e.store.Versions(e.root, e.path)
		return len(vs) == 1 && vs[0].Size == int64(len("unsaved\n"))
	})
}

func TestRecordGoesThroughStore(t *testing.T) {
	e := newEnv(t)
	content := []byte("saved")
	e.ui.Record(e.path, content, "")
	content[0] = 'X'
	e.waitFor("recorded", func() bool {
		vs, _ := e.store.Versions(e.root, e.path)
		if len(vs) != 1 {
			return false
		}
		got, _ := e.store.Read(vs[0].Hash)
		return string(got) == "saved"
	})
}

func TestRecordReportsLowDiskOnce(t *testing.T) {
	e := newEnv(t)
	e.store.free = func(string) (uint64, error) { return 0, nil }
	e.ui.Record(e.path, []byte("a"), "")
	e.ui.Record(e.path, []byte("b"), "")
	deadline := time.Now().Add(waitTimeout)
	for len(e.host.Updates) < 2 {
		if time.Now().After(deadline) {
			t.Fatal("timed out waiting for both records")
		}
		time.Sleep(waitStep)
	}
	e.host.Flush()
	if len(e.host.Notices) != 1 {
		t.Errorf("notices %q", e.host.Notices)
	}
}

func TestRecordIgnoresTooLarge(t *testing.T) {
	e := newEnv(t)
	e.ui.reportAuto(ErrTooLarge)
	if len(e.host.Notices) != 0 {
		t.Errorf("notices %q", e.host.Notices)
	}
}

func TestErrorStateOffersRetry(t *testing.T) {
	e := newEnv(t)
	x, _ := e.store.index(e.root)
	if err := os.Mkdir(e.store.indexPath(x.key), 0o755); err != nil {
		t.Fatal(err)
	}
	delete(e.store.indexes, x.key)
	e.show()
	e.waitFor("error", func() bool { return e.tt.HasText("Cannot load history") })
	if err := os.Remove(e.store.indexPath(x.key)); err != nil {
		t.Fatal(err)
	}
	if err := e.tt.Click("Retry"); err != nil {
		t.Fatal(err)
	}
	e.waitFor("empty after retry", e.showsEmptyHistory)
}

func TestMissingFileShowsDeleted(t *testing.T) {
	e := newEnv(t)
	e.seed(oldText)
	e.show()
	e.waitReady()
	if !e.tt.HasText("File deleted") {
		t.Errorf("texts %q", e.tt.Texts())
	}
}

func TestRunActions(t *testing.T) {
	e := newEnv(t)
	if e.ui.Run("nope") {
		t.Error("unknown action ran")
	}
	e.host.Path = ""
	if !e.ui.Run(ActionShow) || len(e.host.Notices) != 1 {
		t.Errorf("notices %q", e.host.Notices)
	}
	e.host.Path = e.path
	if !e.ui.Run(ActionShow) || e.host.Views[ViewPrefix+e.path] == nil {
		t.Error("history not opened")
	}
	for _, a := range Actions {
		if a.ID == "" || a.Title == "" || a.Category == "" {
			t.Errorf("incomplete action %+v", a)
		}
	}
}

func TestRenamedMovesHistoryAndPage(t *testing.T) {
	e := newEnv(t)
	e.seed(oldText)
	to := filepath.Join(e.root, "b.txt")
	e.ui.ShowHistory(e.path)
	e.ui.Renamed(e.path, to)
	e.waitFor("renamed", func() bool {
		vs, _ := e.store.Versions(e.root, to)
		return len(vs) == 1
	})
	if e.ui.pages[to] == nil || e.ui.pages[e.path] != nil {
		t.Error("page not moved")
	}
}

func TestNoUnnamedButtons(t *testing.T) {
	e := newEnv(t)
	e.seed(oldText)
	testutil.WriteFile(e.t, e.path, currentText)
	e.show()
	e.waitReady()
	for _, a := range e.tt.AccessAll() {
		if a.Role == ui.RoleButton && a.Name == "" {
			t.Errorf("button without name at %v", a.Bounds)
		}
	}
}
