package gitui

import (
	"errors"
	"fmt"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/egoist/mygo/ui/editor"
)

func TestFormatHelpers(t *testing.T) {
	if got := shortHash("0123456789abcdef"); got != "01234567" {
		t.Fatalf("shortHash = %q", got)
	}
	now := time.Date(2026, 3, 10, 12, 0, 0, 0, time.UTC)
	cases := map[time.Time]string{
		now.Add(-time.Hour):                         "Today 11:00",
		now.Add(-20 * time.Hour):                    "Yesterday 16:00",
		time.Date(2026, 1, 2, 9, 5, 0, 0, time.UTC): "Jan 2 09:05",
		time.Date(2024, 1, 2, 9, 5, 0, 0, time.UTC): "Jan 2, 2024",
	}
	for in, want := range cases {
		if got := formatTime(in, now); got != want {
			t.Errorf("formatTime(%v) = %q, want %q", in, got, want)
		}
	}
	if got := syncLabel(2, 3); got != "3↓ 2↑" {
		t.Fatalf("syncLabel = %q", got)
	}
	if got := syncLabel(0, 0); got != "" {
		t.Fatalf("syncLabel(0,0) = %q", got)
	}
}

func TestRefBadges(t *testing.T) {
	got := refBadges([]string{"HEAD -> main", "origin/main", "tag: v1", "feature"}, map[string]bool{"origin": true})
	want := []refBadge{{"main", refHead}, {"origin/main", refRemote}, {"v1", refTag}, {"feature", refLocal}}
	if len(got) != len(want) {
		t.Fatalf("got %v", got)
	}
	for i := range want {
		if got[i] != want[i] {
			t.Errorf("badge %d = %v, want %v", i, got[i], want[i])
		}
	}
}

func TestAppendIgnore(t *testing.T) {
	if got := appendIgnore("", "a/b.txt"); got != "/a/b.txt\n" {
		t.Fatalf("got %q", got)
	}
	if got := appendIgnore("x", "y"); got != "x\n/y\n" {
		t.Fatalf("got %q", got)
	}
	if got := appendIgnore("/y\n", "y"); got != "/y\n" {
		t.Fatalf("duplicate added: %q", got)
	}
}

func testStatus() *git.Status {
	return statusOf(
		git.FileStatus{Path: "staged.go", Index: 'M', WorkTree: '.'},
		git.FileStatus{Path: "both.go", Index: 'M', WorkTree: 'M'},
		git.FileStatus{Path: "work.go", Index: '.', WorkTree: 'M'},
		untrackedNew,
		git.FileStatus{Path: "conflict.go", Index: 'U', WorkTree: 'U', Conflict: true},
	)
}

func TestChangeGroups(t *testing.T) {
	groups := changeGroups(testStatus())
	var got []string
	for gi, rows := range groups {
		for _, r := range rows {
			got = append(got, groupIDs[gi]+":"+r.file.Path+":"+string(r.code()))
		}
	}
	want := "merge:conflict.go:U,staged:both.go:M,staged:staged.go:M,changes:both.go:M,changes:new.go:?,changes:work.go:M"
	if strings.Join(got, ",") != want {
		t.Fatalf("groups = %s", strings.Join(got, ","))
	}
	if gitStatus('?') != token.GitUntracked || gitStatus('U') != token.GitConflict || gitStatus('.') != token.GitNone || gitStatus('T') != token.GitModified {
		t.Fatal("gitStatus maps codes wrong")
	}
	empty := flattenChanges(changeGroups(nil), true, sortPath, nil)
	if len(empty) != 1 || empty[0].group != groupChanges || len(empty[0].rows) != 0 {
		t.Fatalf("empty status = %+v", empty)
	}
}

func TestChangeTree(t *testing.T) {
	files := []string{"src/ui/a.go", "src/ui/b.go", "README.md", "docs/guide/intro.md", "src/main.go"}
	st := &git.Status{}
	for _, f := range files {
		st.Files = append(st.Files, git.FileStatus{Path: f, Index: '.', WorkTree: 'M'})
	}
	groups := changeGroups(st)
	describe := func(entries []changeEntry) string {
		var out []string
		for _, e := range entries {
			out = append(out, strings.Repeat(">", e.depth)+e.label)
		}
		return strings.Join(out, ",")
	}
	tree := flattenChanges(groups, true, sortPath, nil)
	want := "Changes,>docs/guide,>>intro.md,>src,>>ui,>>>a.go,>>>b.go,>>main.go,>README.md"
	if got := describe(tree); got != want {
		t.Fatalf("tree = %s", got)
	}
	if tree[3].kind != entryDir || len(tree[3].rows) != 3 {
		t.Fatalf("src rows = %+v", tree[3])
	}
	closed := map[string]bool{tree[3].key: true}
	if got := describe(flattenChanges(groups, true, sortPath, closed)); got != "Changes,>docs/guide,>>intro.md,>src,>README.md" {
		t.Fatalf("collapsed = %s", got)
	}
	closed = map[string]bool{groupKey(groupChanges): true}
	if got := describe(flattenChanges(groups, true, sortPath, closed)); got != "Changes" {
		t.Fatalf("collapsed group = %s", got)
	}
	list := flattenChanges(groups, false, sortPath, nil)
	if got := describe(list); got != "Changes,>README.md,>intro.md,>main.go,>a.go,>b.go" || list[2].path != "docs/guide" {
		t.Fatalf("list = %s, dir %q", got, list[2].path)
	}
	sel := map[string]bool{tree[3].key: true, tree[5].key: true, tree[8].key: true}
	rows := selectedRows(tree, func(k string) bool { return sel[k] })
	if paths := strings.Join(rowPaths(rows), ","); paths != "src/ui/a.go,src/ui/b.go,src/main.go,README.md" {
		t.Fatalf("selected rows = %s", paths)
	}
}

func TestPlanRollback(t *testing.T) {
	rows := []changeRow{
		{group: groupChanges, file: git.FileStatus{Path: "u", Index: '?', WorkTree: '?'}},
		{group: groupChanges, file: git.FileStatus{Path: "w"}},
		{group: groupStaged, file: git.FileStatus{Path: "a", Index: 'A'}},
		{group: groupStaged, file: git.FileStatus{Path: "r", OrigPath: "o", Index: 'R'}},
		{group: groupStaged, file: git.FileStatus{Path: "m", Index: 'M'}},
		{group: groupMerge, file: git.FileStatus{Path: "c"}},
	}
	p := planRollback(rows)
	check := func(name string, got []string, want string) {
		if strings.Join(got, ",") != want {
			t.Errorf("%s = %v, want %s", name, got, want)
		}
	}
	check("untracked", p.untracked, "u")
	check("discard", p.discard, "w,o,m")
	check("unstage", p.unstage, "a,r,o,m")
}

func TestParseNameStatus(t *testing.T) {
	files, err := parseNameStatus("M\x00a.go\x00R100\x00old.go\x00new.go\x00D\x00gone.go\x00")
	if err != nil {
		t.Fatal(err)
	}
	if len(files) != 3 || files[1].OrigPath != "old.go" || files[1].Path != "new.go" || files[2].Status != 'D' {
		t.Fatalf("files = %+v", files)
	}
	if _, err := parseNameStatus("R100\x00only\x00"); err == nil {
		t.Fatal("truncated rename accepted")
	}
	if files, err := parseNameStatus(""); err != nil || len(files) != 0 {
		t.Fatalf("empty = %v, %v", files, err)
	}
}

func TestCheckName(t *testing.T) {
	for _, bad := range []string{"", "-x", "a b", "a\nb"} {
		if checkName(bad) == nil {
			t.Errorf("checkName(%q) accepted", bad)
		}
	}
	if checkName("feature/x") != nil {
		t.Error("valid name rejected")
	}
	if checkURL("-u") == nil || checkURL("https://example.com/r.git") != nil {
		t.Error("checkURL wrong")
	}
}

func entryNames(entries []branchEntry) string {
	var flat []string
	for _, e := range entries {
		if e.header {
			flat = append(flat, "#"+e.title)
		} else {
			flat = append(flat, e.name)
		}
	}
	return strings.Join(flat, ",")
}

func TestBranchEntries(t *testing.T) {
	now := time.Now()
	branches := []git.Branch{
		{Name: "main", Current: true, Time: now},
		{Name: "zeta", Time: now.Add(-time.Hour)},
		{Name: "alpha", Time: now.Add(-2 * time.Hour)},
		{Name: "origin/HEAD", Remote: true},
		{Name: "origin/main", Remote: true, Time: now},
	}
	tags := []git.Tag{{Name: "v1", Time: now.Add(-time.Hour)}, {Name: "v2", Time: now}}
	entries := buildBranchEntries(branches, tags, refQuery{kinds: allRefKinds})
	want := "#branches,main,zeta,alpha,#remote branches,origin/main,#tags,v2,v1"
	if got := entryNames(entries); got != want {
		t.Fatalf("entries = %s, want %s", got, want)
	}
	keys := map[string]bool{}
	for _, e := range entries {
		if keys[e.key()] {
			t.Fatalf("duplicate key %s", e.key())
		}
		keys[e.key()] = true
	}
	filtered := buildBranchEntries(branches, tags, refQuery{kinds: allRefKinds, text: "alp"})
	if len(filtered) != 2 || filtered[1].name != "alpha" {
		t.Fatalf("filtered = %+v", filtered)
	}
	skipped := buildBranchEntries(branches, tags, refQuery{kinds: []branchKind{kindLocal, kindRemote}, skip: map[string]bool{"main": true, "origin/main": true}, upstream: "origin/main"})
	if got := entryNames(skipped); got != "origin/main,#branches,zeta,alpha" || skipped[0].note != upstreamNote {
		t.Fatalf("skipped = %s", got)
	}
	withHead := buildBranchEntries(branches, nil, refQuery{kinds: []branchKind{kindLocal}, head: "abc1234567", flat: true})
	if got := entryNames(withHead); got != "HEAD,main,zeta,alpha" || refDescription(withHead[0], now) != "abc1234" {
		t.Fatalf("with head = %s", got)
	}
}

func TestRefDescriptionFollowsVSCode(t *testing.T) {
	now := time.Now()
	local := branchEntry{kind: kindLocal, name: "main", branch: git.Branch{OID: "1234567890", Upstream: "origin/main", Ahead: 2, Behind: 1, Time: now.Add(-2 * time.Hour), Author: "Ada", Subject: "Fix it"}}
	if got, want := refDescription(local, now), "1\u2193 2\u2191 \u2022 2h ago \u2022 Ada \u2022 1234567 \u2022 Fix it"; got != want {
		t.Errorf("local = %q, want %q", got, want)
	}
	if got := refDescription(branchEntry{kind: kindLocal, branch: git.Branch{OID: "1234567890"}}, now); got != "1234567" {
		t.Errorf("no details = %q", got)
	}
	if got := refDescription(branchEntry{kind: kindTag, tag: git.Tag{OID: "1234567890"}}, now); got != "Tag at 1234567" {
		t.Errorf("tag = %q", got)
	}
}

func TestSanitizeNames(t *testing.T) {
	for in, want := range map[string]string{
		"feature x":  "feature-x",
		"-lead":      "lead",
		"a..b":       "a-b",
		"name.lock":  "name-",
		"  spaced  ": "spaced",
		"ok/branch":  "ok/branch",
		"":           "",
		"tilde~name": "tilde-name",
	} {
		if got := sanitizeBranchName(in); got != want {
			t.Errorf("sanitizeBranchName(%q) = %q, want %q", in, got, want)
		}
	}
	if got := tagNameChars.ReplaceAllString("v1.0 beta", "-"); got != "v1.0-beta" {
		t.Errorf("tag name = %q", got)
	}
}

func TestMergeModel(t *testing.T) {
	base := "a\nb\nc\n"
	ours := "a\nB1\nc\n"
	theirs := "a\nB2\nc\nd\n"
	m := newMergeModel(base, ours, theirs)
	if m.unresolved() != 1 {
		t.Fatalf("unresolved = %d", m.unresolved())
	}
	if m.clean() {
		t.Fatal("conflict reported clean")
	}
	if got := m.result(); got != "a\nb\nc\nd\n" {
		t.Fatalf("auto result = %q", got)
	}
	conflict := -1
	for i, ch := range m.chunks {
		if ch.Kind == git.ChunkConflict {
			conflict = i
		}
	}
	m.choose(conflict, choiceOurs)
	if got := m.result(); got != "a\nB1\nc\nd\n" {
		t.Fatalf("ours result = %q", got)
	}
	m.choose(conflict, choiceTheirs)
	if got := m.result(); got != "a\nB1\nB2\nc\nd\n" {
		t.Fatalf("both result = %q", got)
	}
	m.acceptAll(false)
	if got := m.result(); got != theirs {
		t.Fatalf("accept right = %q", got)
	}
	r := m.ranges(sideTheirs)
	if r[len(r)-1].end != 4 {
		t.Fatalf("ranges = %v", r)
	}
	if !newMergeModel(base, "a\nb\nc\nx\n", "z\nb\nc\n").clean() {
		t.Fatal("clean merge reported conflicts")
	}
}

func TestTodo(t *testing.T) {
	items := []git.TodoItem{{Action: git.ActionPick, OID: "a1"}, {Action: git.ActionPick, OID: "b2"}, {Action: git.ActionPick, OID: "c3"}}
	actions := []string{"pick", "fixup", "drop"}
	if _, err := buildTodo(items, actions); err != nil {
		t.Fatal(err)
	}
	if _, err := buildTodo(items, []string{"drop", "squash", "pick"}); !errors.Is(err, errSquashFirst) {
		t.Fatalf("err = %v", err)
	}
	if j := moveTodo(items, actions, 0, 1); j != 1 || items[1].OID != "a1" || actions[1] != "pick" {
		t.Fatalf("move = %d %v %v", j, items, actions)
	}
	if j := moveTodo(items, actions, 0, -1); j != 0 {
		t.Fatalf("move above top = %d", j)
	}
	key, ok := setTodoAction(items, "c3ffff", git.ActionReword)
	if !ok || key != "c3" || items[2].Action != git.ActionReword {
		t.Fatalf("setTodoAction = %q %v %v", key, ok, items)
	}
}

func TestShelfRoom(t *testing.T) {
	if err := checkShelfRoom(shelfCapBytes-10, 5); err != nil {
		t.Fatal(err)
	}
	err := checkShelfRoom(shelfCapBytes-10, 20)
	var full errShelfFull
	if !errors.As(err, &full) || !strings.Contains(err.Error(), "200 MB") {
		t.Fatalf("err = %v", err)
	}
}

func TestHashHitDoesNotShiftLaterPages(t *testing.T) {
	r := &fakeRepo{status: &git.Status{}}
	for i := range 5 {
		r.commits = append(r.commits, git.Commit{OID: fmt.Sprintf("abcd%d", i)})
	}
	g, h := newFakeGit(t, r)
	g.SetSettings(Settings{LogPageSize: 2})
	s := newLogState(g, "")
	s.applied.Set(logFilter{text: "abcd3", branch: s.defaultBranch()})
	s.reload()
	for !s.done.Peek() {
		h.drain(t, func() bool { return !s.loading.Peek() })
		s.loadPage()
	}
	var got []string
	for _, c := range s.data.Peek().commits {
		got = append(got, c.OID)
	}
	if want := []string{"abcd3", "abcd0", "abcd1", "abcd2", "abcd4"}; !slices.Equal(got, want) {
		t.Errorf("commits = %v, want %v", got, want)
	}
}

func TestLogHelpers(t *testing.T) {
	if !isHashLike("abc123") || isHashLike("abc") || isHashLike("xyz123") {
		t.Fatal("isHashLike wrong")
	}
	page := []git.Commit{{OID: "a"}, {OID: "b"}}
	if got := prependMissing([]git.Commit{{OID: "b"}}, page); len(got) != 2 {
		t.Fatalf("duplicate prepended: %v", got)
	}
	if got := prependMissing([]git.Commit{{OID: "c"}}, page); got[0].OID != "c" {
		t.Fatalf("hit not first: %v", got)
	}
	s := newLogState(nil, "")
	if o := s.options(10); !o.All || o.Skip != 10 || o.Max != defaultLogPageSize {
		t.Fatalf("options = %+v", o)
	}
	s.applied.Set(logFilter{branch: "dev", author: "ada", path: "x"})
	if o := s.options(0); o.All || o.Revs[0] != "dev" || o.Author != "ada" || o.Paths[0] != "x" {
		t.Fatalf("filtered options = %+v", o)
	}
	if s.showsGraph() {
		t.Fatal("graph shown with a path filter")
	}
	h := newLogState(nil, "f.go")
	if o := h.options(0); o.All || !o.Follow || o.Paths[0] != "f.go" {
		t.Fatalf("history options = %+v", o)
	}
	s.data.Set(logData{commits: []git.Commit{{OID: "c", Parents: []string{"b"}}, {OID: "b", Parents: []string{"a"}}, {OID: "a"}}})
	if s.childOf("a") != 1 || s.childOf("c") != -1 {
		t.Fatal("childOf wrong")
	}
}

func TestGraphWidth(t *testing.T) {
	lane, pad := token.GraphLaneWidth.Px(), token.Space6.Px()
	if graphWidth(nil) != lane+pad {
		t.Fatal("empty graph width")
	}
	if graphWidth([]git.GraphRow{{Width: maxLanes * 2}}) != maxLanes*lane+pad {
		t.Fatal("graph width not capped")
	}
}

func TestBlameLabel(t *testing.T) {
	now := time.Now()
	bl := git.BlameLine{OID: "0123456789", Author: "Ada", Time: now, Summary: "Fix"}
	if got := blameLabel(bl, blameOptions{}, now); !strings.HasPrefix(got, "Ada, Today") || !strings.HasSuffix(got, " · Fix") {
		t.Fatalf("label = %q", got)
	}
	if got := blameLabel(bl, blameOptions{hideAuthor: true, hideDate: true, showHash: true, hideSummary: true}, now); got != "01234567" {
		t.Fatalf("label = %q", got)
	}
	if got := blameLabel(git.BlameLine{OID: strings.Repeat("0", 40)}, blameOptions{}, now); got != notCommittedText {
		t.Fatalf("uncommitted label = %q", got)
	}
}

func TestLineChange(t *testing.T) {
	base := editor.NewBuffer("a\nb\nc\nd\n")
	buf := editor.NewBuffer("a\nB\nc\nd\ne\n")
	d := &editor.DiffState{Old: base, New: buf}
	hunks := d.Hunks()
	if len(hunks) != 2 {
		t.Fatalf("hunks = %+v", hunks)
	}
	if hunkAt(hunks, 1) != 0 || hunkAt(hunks, 4) != 1 || hunkAt(hunks, 2) != -1 {
		t.Fatalf("hunkAt wrong for %+v", hunks)
	}
	rollbackHunk(buf, base, hunks[0])
	if buf.String() != "a\nb\nc\nd\ne\n" {
		t.Fatalf("after rollback = %q", buf.String())
	}
}

func oneLineDiff(path, old, cur string) git.FileDiff {
	return git.FileDiff{OldPath: path, NewPath: path, Hunks: []git.Hunk{{OldStart: 1, OldLines: 1, NewStart: 1, NewLines: 1,
		Lines: []git.Line{{Kind: '-', Text: old}, {Kind: '+', Text: cur}}}}}
}

func TestFileDiffItems(t *testing.T) {
	items := fileDiffItems([]git.FileDiff{oneLineDiff("a.txt", "x", "y"), {OldPath: "b.bin", NewPath: "b.bin", Binary: true}})
	if len(items) != 2 || items[0].patch == nil || items[0].code != 'M' || !items[1].binary {
		t.Fatalf("items = %+v", items)
	}
}
