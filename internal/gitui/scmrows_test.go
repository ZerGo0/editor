package gitui

import (
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"

	"github.com/ZerGo0/editor/internal/git"
)

func rowOf(gr group, path string, index, workTree byte) changeRow {
	return changeRow{group: gr, file: git.FileStatus{Path: path, Index: index, WorkTree: workTree, Conflict: gr == groupMerge}}
}

func TestStatusTextMatchesVSCode(t *testing.T) {
	cases := []struct {
		row  changeRow
		want string
	}{
		{rowOf(groupStaged, "a", 'M', '.'), "Index Modified"},
		{rowOf(groupStaged, "a", 'A', '.'), "Index Added"},
		{rowOf(groupStaged, "a", 'D', '.'), "Index Deleted"},
		{rowOf(groupStaged, "a", 'R', '.'), "Index Renamed"},
		{rowOf(groupChanges, "a", '.', 'M'), "Modified"},
		{rowOf(groupChanges, "a", '.', 'D'), "Deleted"},
		{rowOf(groupChanges, "a", '?', '?'), "Untracked"},
		{rowOf(groupMerge, "a", 'U', 'U'), "Conflict: Both Modified"},
		{rowOf(groupMerge, "a", 'D', 'U'), "Conflict: Deleted By Us"},
		{rowOf(groupMerge, "a", 'U', 'D'), "Conflict: Deleted By Them"},
		{rowOf(groupMerge, "a", 'A', 'A'), "Conflict: Both Added"},
	}
	for _, c := range cases {
		if got := statusText(c.row); got != c.want {
			t.Errorf("%s/%c%c = %q, want %q", c.row.file.Path, c.row.file.Index, c.row.file.WorkTree, got, c.want)
		}
	}
}

func TestListSortKeys(t *testing.T) {
	rows := []changeRow{rowOf(groupChanges, "z/a.go", '.', 'M'), rowOf(groupChanges, "a/b.go", '.', 'D'), rowOf(groupChanges, "m/c.go", '.', 'M')}
	order := func(key sortKey) string {
		return strings.Join(rowPaths(sortRows(rows, key)), ",")
	}
	if got := order(sortPath); got != "z/a.go,a/b.go,m/c.go" {
		t.Errorf("path order keeps the model order, got %s", got)
	}
	if got := order(sortName); got != "z/a.go,a/b.go,m/c.go" {
		t.Errorf("name order = %s", got)
	}
	if got := order(sortStatus); got != "a/b.go,m/c.go,z/a.go" {
		t.Errorf("status order = %s", got)
	}
}

func TestChangesViewIsAListByDefault(t *testing.T) {
	g, _ := newFakeGit(t, &fakeRepo{status: &git.Status{Branch: "main", OID: "a", Files: []git.FileStatus{{Path: "src/a.go", Index: '.', WorkTree: 'M'}}}})
	entries := g.changes.current()
	if len(entries) != 2 || entries[1].kind != entryFile || entries[1].path != "src" {
		t.Fatalf("entries = %+v", entries)
	}
}

func TestChangeEntriesAreBuiltAgainOnlyWhenTheirInputsChange(t *testing.T) {
	g, _ := newFakeGit(t, &fakeRepo{status: &git.Status{Branch: "main", OID: "a", Files: []git.FileStatus{{Path: "src/a.go", Index: '.', WorkTree: 'M'}}}})
	first := g.changes.current()
	if again := g.changes.current(); &again[0] != &first[0] {
		t.Error("entries were built again with the same inputs")
	}
	g.changes.setTree(true)
	if tree := g.changes.current(); &tree[0] == &first[0] {
		t.Error("entries were not built again after the layout changed")
	}
}

func TestDiscardQuestionsMatchVSCode(t *testing.T) {
	tracked := []changeRow{rowOf(groupChanges, "dir/a.go", '.', 'M')}
	if q := trackedQuestion(tracked); q.message != "Are you sure you want to discard changes in 'a.go'?" || q.action != "Discard File" {
		t.Errorf("one tracked file: %+v", q)
	}
	many := append(tracked, rowOf(groupChanges, "b.go", '.', 'M'))
	if q := trackedQuestion(many); !strings.HasPrefix(q.message, "Are you sure you want to discard ALL changes in 2 files?\n\nThis is IRREVERSIBLE!") || q.action != "Discard All 2 Files" {
		t.Errorf("many tracked files: %+v", q)
	}
	deleted := []changeRow{rowOf(groupChanges, "a.go", '.', 'D')}
	if q := trackedQuestion(deleted); q.message != "Are you sure you want to restore 'a.go'?" || q.action != "Restore File" {
		t.Errorf("one deleted file: %+v", q)
	}
	untracked := []changeRow{rowOf(groupChanges, "n.go", '?', '?')}
	q := untrackedQuestion(untracked, true)
	if q.message != "Are you sure you want to DELETE the following untracked file: 'n.go'?" || q.detail != "You can restore this file from the Trash." || q.action != "Move to Trash" {
		t.Errorf("one untracked file: %+v", q)
	}
	q = untrackedQuestion(append(untracked, rowOf(groupChanges, "m.go", '?', '?')), false)
	if !strings.Contains(q.message, "DELETE the 2 untracked files?\n\nThis is IRREVERSIBLE!\nThese files will be FOREVER LOST") || q.action != "Delete All 2 Files" {
		t.Errorf("untracked files without the Trash: %+v", q)
	}
	mixed := mixedQuestion(tracked, untracked, true)
	if !slices.Equal(mixed.actions, []string{"Discard 1 Tracked File", "Discard All 2 Files"}) || !strings.Contains(mixed.message, "Are you sure you want to discard changes in 'a.go'?") {
		t.Errorf("mixed: %+v", mixed)
	}
}

func discardRepo(t *testing.T) (*Git, *fakeHost, *fakeRepo) {
	t.Helper()
	return repoWith(t, git.FileStatus{Path: "a.go", Index: '.', WorkTree: 'M'}, untrackedNew)
}

func TestDiscardMovesUntrackedFilesToTheTrash(t *testing.T) {
	g, h, r := discardRepo(t)
	h.choice = 1
	g.rollback(changeGroups(g.status())[groupChanges])
	h.drain(t, func() bool { return r.called("discard a.go") && len(r.trash) > 0 })
	if len(h.questions()) != 1 || !strings.Contains(h.questions()[0], "DELETE the following untracked file: 'new.go'?") {
		t.Errorf("asks = %v", h.questions())
	}
	if want := []string{filepath.Join(r.dir, "new.go")}; !slices.Equal(r.trash, want) {
		t.Errorf("trashed = %v, want %v", r.trash, want)
	}
	if r.called("clean new.go") {
		t.Error("untracked file was deleted for good")
	}
}

func TestDiscardAsksBeforeDeletingForGoodWhenTheTrashFails(t *testing.T) {
	g, h, r := discardRepo(t)
	r.trashErr = errors.New("no trash")
	g.rollback(changeGroups(g.status())[groupChanges][1:])
	h.drain(t, func() bool { return r.called("clean new.go") })
	if len(h.questions()) != 2 || h.questions()[1] != trashFailedMessage {
		t.Errorf("asks = %v", h.questions())
	}
}

func TestDiscardMixedSelectionCanKeepUntrackedFiles(t *testing.T) {
	g, h, r := discardRepo(t)
	h.choice = 0
	g.rollback(changeGroups(g.status())[groupChanges])
	h.drain(t, func() bool { return r.called("discard a.go") })
	if len(r.trash) != 0 || r.called("clean new.go") {
		t.Errorf("tracked-only choice touched the untracked file: trash %v", r.trash)
	}
}

func TestStagingConflictMarkersAsksFirst(t *testing.T) {
	g, h, r := repoWith(t, git.FileStatus{Path: "c.go", Index: 'U', WorkTree: 'U', Conflict: true})
	if err := os.WriteFile(filepath.Join(r.dir, "c.go"), []byte("a\n<<<<<<< HEAD\nb\n=======\nc\n>>>>>>> x\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	g.stageRows(changeGroups(g.status())[groupMerge])
	h.drain(t, func() bool { return r.called("stage c.go") })
	if len(h.questions()) != 1 || h.questions()[0] != "Are you sure you want to stage c.go with merge conflicts?" {
		t.Errorf("asks = %v", h.questions())
	}
}

func TestStagingResolvedConflictsDoesNotAsk(t *testing.T) {
	g, h, r := repoWith(t, git.FileStatus{Path: "c.go", Index: 'U', WorkTree: 'U', Conflict: true})
	if err := os.WriteFile(filepath.Join(r.dir, "c.go"), []byte("resolved\n"), 0o644); err != nil {
		t.Fatal(err)
	}
	g.stageRows(changeGroups(g.status())[groupMerge])
	h.drain(t, func() bool { return r.called("stage c.go") })
	if len(h.questions()) != 0 {
		t.Errorf("asks = %v", h.questions())
	}
}

func TestStagingDeletionConflictsOffersKeepOrDelete(t *testing.T) {
	g, h, r := repoWith(t,
		git.FileStatus{Path: "gone.go", Index: 'U', WorkTree: 'D', Conflict: true},
		git.FileStatus{Path: "ours.go", Index: 'D', WorkTree: 'U', Conflict: true})
	h.choice = 1
	g.stageRows(changeGroups(g.status())[groupMerge])
	h.drain(t, func() bool { return r.called("remove gone.go,ours.go") })
	want := []string{
		"File \"gone.go\" was deleted by them and modified by us.\n\nWhat would you like to do?",
		"File \"ours.go\" was deleted by us and modified by them.\n\nWhat would you like to do?",
	}
	if !slices.Equal(h.questions(), want) {
		t.Errorf("asks = %q", h.questions())
	}
}

func TestOpenHEADFileSources(t *testing.T) {
	cases := []struct {
		row     changeRow
		rev, at string
		ok      bool
	}{
		{rowOf(groupStaged, "a.go", 'M', '.'), headRev, "a.go", true},
		{rowOf(groupStaged, "a.go", 'A', '.'), "", "", false},
		{rowOf(groupChanges, "a.go", '.', 'M'), headRev, "a.go", true},
		{rowOf(groupChanges, "a.go", 'M', 'M'), indexRev, "a.go", true},
		{rowOf(groupChanges, "a.go", '?', '?'), "", "", false},
		{rowOf(groupChanges, "a.go", '.', 'D'), "", "", false},
	}
	for _, c := range cases {
		rev, rel, ok := headSource(c.row)
		if rev != c.rev || rel != c.at || ok != c.ok {
			t.Errorf("%s %c%c = %q %q %v", groupIDs[c.row.group], c.row.file.Index, c.row.file.WorkTree, rev, rel, ok)
		}
	}
	g, h, _ := discardRepo(t)
	g.openHEADFile(changeGroups(g.status())[groupChanges][1])
	if len(h.notes) != 1 || h.notes[0] != "HEAD version of \"new.go\" is not available." {
		t.Errorf("notes = %v", h.notes)
	}
}

func TestRowClickOpensWhatVSCodeOpens(t *testing.T) {
	r := &fakeRepo{status: &git.Status{Branch: "main", OID: "a", Files: []git.FileStatus{
		{Path: "a.go", Index: '.', WorkTree: 'M'},
		{Path: "s.go", Index: 'M', WorkTree: '.'},
		{Path: "n.go", Index: '?', WorkTree: '?'},
		{Path: "d.go", Index: '.', WorkTree: 'D'},
	}}}
	g, h := newFakeGit(t, r)
	writeWorkFile(t, r.dir, "n.go")
	rows := changeGroups(g.status())
	for _, row := range []changeRow{rows[groupChanges][0], rows[groupChanges][1], rows[groupChanges][2], rows[groupStaged][0]} {
		g.openRowDiff(row)
	}
	if h.views[diffSource{kind: diffWorkTree, path: "a.go"}.id()] != "a.go (Working Tree)" ||
		h.views[diffSource{kind: diffStaged, path: "s.go"}.id()] != "s.go (Index)" ||
		h.views[revisionViewPrefix+"HEAD:d.go"] != "d.go (Deleted)" {
		t.Errorf("views = %v", h.views)
	}
	if !slices.Equal(h.opened, []string{filepath.Join(r.dir, "n.go")}) {
		t.Errorf("untracked file opens itself: %v", h.opened)
	}
}

func TestOpenChangeCommandFallsBackToTheChangesGroup(t *testing.T) {
	g, h, _ := discardRepo(t)
	if !g.Run("git.openChange") {
		t.Fatal("git.openChange is not registered")
	}
	if _, ok := h.views[changesViewPrefix+groupIDs[groupChanges]]; !ok {
		t.Errorf("views = %v", h.views)
	}
}

func TestStageCommandsActOnTheActiveFileAndTheGroup(t *testing.T) {
	g, h, r := discardRepo(t)
	h.active = filepath.Join(r.dir, "a.go")
	g.Run("git.stage")
	h.drain(t, func() bool { return r.called("stage a.go") })
	g.Run("git.stageAll")
	h.drain(t, func() bool { return r.called("stage a.go,new.go") })
	g.Run("git.unstage")
	h.settle()
	if r.called("unstage a.go") {
		t.Error("git.unstage touched a file that is not staged")
	}
}
