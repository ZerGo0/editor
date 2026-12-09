package multidiff

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"image"
	"image/png"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/host"
	"github.com/ZerGo0/editor/internal/viewer"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	testWidth      = 1100
	testHeight     = 700
	hunkLines      = 12
	testSet        = "set"
	treeScrollDown = 2000
	testFileName   = "file.txt"
	loadWait       = 5 * time.Second
	scrollBarSlack = 0.01
)

func patchFor(t testing.TB, path string, changed int) *editor.FilePatch {
	t.Helper()
	var b strings.Builder
	fmt.Fprintf(&b, "diff --git a/%s b/%s\n--- a/%s\n+++ b/%s\n@@ -1,%d +1,%d @@\n", path, path, path, path, changed, changed)
	for i := range changed {
		fmt.Fprintf(&b, "-old %d\n", i)
	}
	for i := range changed {
		fmt.Fprintf(&b, "+new %d\n", i)
	}
	fps, err := editor.ParsePatch(b.String())
	if err != nil || len(fps) != 1 {
		t.Fatalf("patch: %v %d", err, len(fps))
	}
	return &fps[0]
}

func testEntries(t testing.TB, n int) []Entry {
	entries := make([]Entry, n)
	for i := range entries {
		p := fmt.Sprintf("dir%02d/%s%03d.txt", i/10, "f", i)
		entries[i] = Entry{Key: p, Path: p, Status: token.GitModified, Adds: hunkLines, Dels: hunkLines, Fingerprint: "v1", Patch: patchFor(t, p, hunkLines)}
	}
	return entries
}

type rig struct {
	v      *View
	tt     *ui.Tester
	viewed *Memory
	c      *ui.Context
}

func (r *rig) post(f func()) { r.c.Post(f) }

func (r *rig) scroll(el ui.AccessInfo, down float32) {
	r.tt.Scroll(el.Bounds.Center(), 0, down)
}

func (r *rig) inGroup(role ui.AccessRole, label, group string) (ui.Point, bool) {
	tree := r.tt.Access()
	for _, n := range tree.Nodes {
		if n.Role != role || n.Label != label {
			continue
		}
		for p := n.Parent; p >= 0; p = tree.Nodes[p].Parent {
			if g := tree.Nodes[p]; g.Role == ui.RoleGroup && g.Label == group {
				b := n.Bounds
				return ui.Point{X: float32(b.X + b.W/2), Y: float32(b.Y + b.H/2)}, true
			}
		}
	}
	return ui.Point{}, false
}

func (r *rig) treeItems() []string {
	var names []string
	for _, n := range r.tt.Access().Nodes {
		if n.Role == ui.RoleTreeItem {
			name, _, _ := strings.Cut(n.Label, ",")
			names = append(names, name)
		}
	}
	return names
}

type rigHost struct {
	host.Host
	post func(func())
}

func (h rigHost) Update(fn func()) { h.post(fn) }

func newRig(t testing.TB, entries []Entry) *rig {
	t.Helper()
	r := &rig{v: New(), viewed: NewMemory()}
	r.v.SetEntries(entries)
	o := Options{Label: "Changes", Set: testSet, Ctx: context.Background(), Post: r.post, Host: rigHost{post: r.post}, Viewed: r.viewed}
	r.tt = ui.NewTester(func() {
		r.c = ui.Current()
		r.v.Render(o)
	}, testWidth, testHeight)
	r.tt.Frame()
	r.tt.Frame()
	return r
}

func (r *rig) settle() {
	for range 4 {
		r.tt.Frame()
	}
}

func (r *rig) until(done func() bool) bool {
	for deadline := time.Now().Add(loadWait); time.Now().Before(deadline); {
		r.tt.Frame()
		if done() {
			return true
		}
	}
	return false
}

func TestRevealScrollsToTheFileHeader(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 30)
	r := newRig(t, entries)
	target := entries[20]
	r.v.Reveal(target.Key)
	r.settle()
	if got := r.v.Top(); got != target.Key {
		t.Fatalf("top file = %q, want %q", got, target.Key)
	}
	header, ok := r.tt.AccessByRole(ui.RoleGroup, target.Path)
	if !ok {
		t.Fatalf("no header for %s: %v", target.Path, r.tt.Texts())
	}
	list, ok := r.tt.AccessByRole(ui.RoleList, "Diffs of Changes")
	if !ok {
		t.Fatal("no list")
	}
	if header.Bounds.Y < list.Bounds.Y || header.Bounds.Y > list.Bounds.Y+token.HeaderHeight.Px() {
		t.Errorf("header at y %.1f, list top %.1f", header.Bounds.Y, list.Bounds.Y)
	}
}

func TestHeaderSticksWhileTheDiffScrolls(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 4)
	for i := range entries {
		entries[i].Patch = patchFor(t, entries[i].Path, 80)
		entries[i].Adds, entries[i].Dels = 80, 80
	}
	r := newRig(t, entries)
	list, _ := r.tt.AccessByRole(ui.RoleList, "Diffs of Changes")
	r.scroll(list, 300)
	r.settle()
	first := r.v.Top()
	header, ok := r.tt.AccessByRole(ui.RoleGroup, first)
	if !ok {
		t.Fatalf("header of %s scrolled away: %v", first, r.tt.Texts())
	}
	if header.Bounds.Y > list.Bounds.Y+token.HeaderHeight.Px() {
		t.Errorf("header at y %.1f, list top %.1f", header.Bounds.Y, list.Bounds.Y)
	}
	if first != entries[0].Key {
		t.Errorf("scrolled 300 DIPs and the top file is %s", first)
	}
}

func TestFindBarStaysBelowTheStickyHeader(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := longEntries(t, 2)
	r := newRig(t, entries)
	r.v.files[entries[0].Key].state.Find("new")
	r.settle()
	list, _ := r.tt.AccessByRole(ui.RoleList, "Diffs of Changes")
	r.scroll(list, 300)
	r.settle()
	header, ok := r.tt.AccessByRole(ui.RoleGroup, entries[0].Path)
	if !ok {
		t.Fatalf("header of %s scrolled away: %v", entries[0].Path, r.tt.Texts())
	}
	bar, ok := r.tt.AccessByRole(ui.RoleToolbar, "Find")
	if !ok {
		t.Fatalf("no find bar: %v", r.tt.Texts())
	}
	if bottom := header.Bounds.Y + header.Bounds.H; bar.Bounds.Y < bottom || bar.Bounds.Y > bottom+token.HeaderHeight.Px() {
		t.Errorf("find bar at y %.1f, sticky header bottom %.1f", bar.Bounds.Y, bottom)
	}
}

func TestFindRevealsAMatchOutOfView(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := longEntries(t, 2)
	r := newRig(t, entries)
	d := r.v.files[entries[0].Key].state
	d.Find("new 79")
	r.settle()
	if r.v.scroll.Y() <= 0 {
		t.Fatalf("the list did not scroll to the match: y %.1f", r.v.scroll.Y())
	}
	diff, _ := r.tt.Find(diffLabelPrefix + entries[0].Path)
	bar, ok := r.tt.AccessByRole(ui.RoleToolbar, "Find")
	if !ok {
		t.Fatalf("no find bar: %v", r.tt.Texts())
	}
	list, _ := r.tt.AccessByRole(ui.RoleList, "Diffs of Changes")
	line := diff.Y + float32(d.LineTop(d.ActiveSide(), d.CursorPos().Line))
	if line < bar.Bounds.Y+bar.Bounds.H || line > list.Bounds.Y+list.Bounds.H {
		t.Errorf("match at y %.1f, find bar bottom %.1f, list bottom %.1f", line, bar.Bounds.Y+bar.Bounds.H, list.Bounds.Y+list.Bounds.H)
	}
}

func TestFindKeepsTheViewForAMatchInView(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := longEntries(t, 2)
	r := newRig(t, entries)
	d := r.v.files[entries[0].Key].state
	d.Find("new 2")
	r.settle()
	d.Run(editor.FindNext)
	r.settle()
	if y := r.v.scroll.Y(); y != 0 {
		t.Errorf("a step to a match in view scrolled the list to y %.1f", y)
	}
}

func TestFindBarStaysInsideItsFile(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := longEntries(t, 2)
	r := newRig(t, entries)
	r.v.files[entries[0].Key].state.Find("new")
	r.settle()
	diff, _ := r.tt.AccessByRole(ui.RoleGroup, diffLabelPrefix+entries[0].Path)
	list, _ := r.tt.AccessByRole(ui.RoleList, "Diffs of Changes")
	r.scroll(list, diff.Bounds.H-token.HeaderHeight.Px())
	r.settle()
	diff, _ = r.tt.AccessByRole(ui.RoleGroup, diffLabelPrefix+entries[0].Path)
	bar, ok := r.tt.AccessByRole(ui.RoleToolbar, "Find")
	if !ok {
		t.Fatalf("no find bar: %v", r.tt.Texts())
	}
	if bar.Bounds.Y < diff.Bounds.Y || bar.Bounds.Y+bar.Bounds.H > diff.Bounds.Y+diff.Bounds.H {
		t.Errorf("find bar from y %.1f to %.1f, diff from %.1f to %.1f", bar.Bounds.Y, bar.Bounds.Y+bar.Bounds.H, diff.Bounds.Y, diff.Bounds.Y+diff.Bounds.H)
	}
}

func longEntries(t testing.TB, n int) []Entry {
	entries := testEntries(t, n)
	for i := range entries {
		entries[i].Patch = patchFor(t, entries[i].Path, 80)
		entries[i].Adds, entries[i].Dels = 80, 80
	}
	return entries
}

func TestScrollBarOnlyMovesForwardWhileScrollingDown(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	const files, steps, step = 40, 30, 400
	entries := testEntries(t, files)
	for i := range entries {
		changed := 1 + i*7%60
		entries[i].Patch = patchFor(t, entries[i].Path, changed)
		entries[i].Adds, entries[i].Dels = changed, changed
	}
	r := newRig(t, entries)
	list, _ := r.tt.AccessByRole(ui.RoleList, "Diffs of Changes")
	s := r.v.scroll
	last, lastTop := float32(0), 0
	for i := range steps {
		r.scroll(list, step)
		r.settle()
		if s.MaxY() <= 0 {
			t.Fatalf("step %d: nothing to scroll", i)
		}
		at := s.Y() / s.MaxY()
		if at < last-scrollBarSlack {
			t.Fatalf("step %d: the scroll bar moved back from %.4f to %.4f", i, last, at)
		}
		top := slices.IndexFunc(r.v.Entries(), func(e Entry) bool { return e.Key == r.v.Top() })
		if top < lastTop {
			t.Fatalf("step %d: the top file moved back from %d to %d", i, lastTop, top)
		}
		last, lastTop = at, top
	}
}

func TestCollapseHidesTheDiff(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 3)
	r := newRig(t, entries)
	if r.v.Held() == 0 {
		t.Fatal("no diff built")
	}
	rowsBefore := len(r.v.currentRows())
	if err := r.tt.Click("Collapse " + entries[0].Path); err != nil {
		t.Fatal(err)
	}
	r.settle()
	if len(r.v.currentRows()) != rowsBefore-1 {
		t.Errorf("rows %d, want %d", len(r.v.currentRows()), rowsBefore-1)
	}
	if err := r.tt.Click("Collapse All"); err != nil {
		t.Fatal(err)
	}
	r.settle()
	if len(r.v.currentRows()) != len(entries) {
		t.Errorf("collapse all left %d rows for %d files", len(r.v.currentRows()), len(entries))
	}
	if err := r.tt.Click("Expand All"); err != nil {
		t.Fatal(err)
	}
	r.settle()
	if len(r.v.currentRows()) != 2*len(entries) {
		t.Errorf("expand all left %d rows", len(r.v.currentRows()))
	}
}

func TestViewedCollapsesAndIsRememberedPerContent(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 3)
	r := newRig(t, entries)
	box, ok := r.inGroup(ui.RoleCheckBox, "Viewed", entries[0].Path)
	if !ok {
		t.Fatalf("no Viewed checkbox: %v", r.tt.Texts())
	}
	r.tt.ClickAt(box)
	r.settle()
	if !r.viewed.IsViewed(testSet, &entries[0]) {
		t.Fatal("the file is not marked viewed")
	}
	if r.v.isOpen(&entries[0]) {
		t.Error("a viewed file stays expanded")
	}
	again := newRig(t, testEntries(t, 3))
	again.v.opts.Viewed = r.viewed
	if !again.v.viewed(&again.v.entries[0]) {
		t.Error("a new view of the same content forgot Viewed")
	}
	changed := testEntries(t, 3)
	changed[0].Fingerprint = "v2"
	if r.viewed.IsViewed(testSet, &changed[0]) {
		t.Error("changed content is still viewed")
	}
}

func TestTreeFollowsTheTopFile(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 30)
	r := newRig(t, entries)
	r.v.Reveal(entries[25].Key)
	r.settle()
	row, ok := r.v.tree.fileRow[entries[25].Key]
	if sel := r.v.tree.sel.Peek(); !ok || sel != row {
		t.Fatalf("tree row %q, selected %q", row, sel)
	}
	if err := r.tt.Click("f003.txt"); err != nil {
		t.Fatal(err)
	}
	r.settle()
	if got := r.v.Top(); got != entries[3].Key {
		t.Errorf("clicking the tree row scrolled to %q", got)
	}
}

func TestTreeCompactsSingleChildFolders(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	const deep = "a/b/c/d/leaf.txt"
	entries := []Entry{
		{Key: deep, Path: deep, Status: token.GitModified, Adds: 1, Dels: 1, Fingerprint: "v1", Patch: patchFor(t, deep, 1)},
		{Key: "a/b/c/e/other.txt", Path: "a/b/c/e/other.txt", Status: token.GitModified, Adds: 1, Dels: 1, Fingerprint: "v1", Patch: patchFor(t, "a/b/c/e/other.txt", 1)},
		{Key: "top.txt", Path: "top.txt", Status: token.GitModified, Adds: 1, Dels: 1, Fingerprint: "v1", Patch: patchFor(t, "top.txt", 1)},
	}
	r := newRig(t, entries)
	type shape struct {
		name, path string
		depth      int
		dir        bool
		entry      int
	}
	want := []shape{
		{name: "a/b/c", path: "a/b/c", depth: 0, dir: true, entry: -1},
		{name: "d", path: "a/b/c/d", depth: 1, dir: true, entry: -1},
		{name: "leaf.txt", path: deep, depth: 2, entry: 0},
		{name: "e", path: "a/b/c/e", depth: 1, dir: true, entry: -1},
		{name: "other.txt", path: "a/b/c/e/other.txt", depth: 2, entry: 1},
		{name: "top.txt", path: "top.txt", depth: 0, entry: 2},
	}
	if len(r.v.tree.rows) != len(want) {
		t.Fatalf("tree rows = %+v", r.v.tree.rows)
	}
	for i, w := range want {
		row := r.v.tree.rows[i]
		if got := (shape{row.name, row.path, row.depth, row.dir, row.entry}); got != w {
			t.Errorf("row %d = %+v, want %+v", i, got, w)
		}
	}
	if _, ok := r.tt.AccessByRole(ui.RoleTreeItem, "a/b/c"); !ok {
		t.Errorf("no compacted folder row: %v", r.tt.Texts())
	}
}

func TestFileCardsAreSeparatedByAGap(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 2)
	r := newRig(t, entries)
	second, ok := r.tt.AccessByRole(ui.RoleGroup, entries[1].Path)
	if !ok {
		t.Fatalf("no header of the second file: %v", r.tt.Texts())
	}
	diff, ok := r.tt.AccessByRole(ui.RoleGroup, diffLabelPrefix+entries[0].Path)
	if !ok {
		t.Fatalf("no diff of the first file: %v", r.tt.Texts())
	}
	if gap := second.Bounds.Y - (diff.Bounds.Y + diff.Bounds.H); gap < token.GapGroup.Px() {
		t.Errorf("gap %.1f between the diff and the next header", gap)
	}
}

func TestTreeFilterShowsTheRowsOfTheTextInTheSameFrame(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 30)
	r := newRig(t, entries)
	input, ok := r.tt.Find(filterLabel)
	if !ok {
		t.Fatal("no filter field")
	}
	r.tt.ClickAt(input.Center())
	r.settle()
	typed := ""
	for _, ch := range "f01" {
		typed += string(ch)
		r.tt.Type(string(ch))
		for _, name := range r.treeItems() {
			if strings.HasSuffix(name, ".txt") && !strings.Contains(name, typed) {
				t.Fatalf("after %q the frame drew %s, a row of an older filter", typed, name)
			}
		}
	}
	if got := r.v.tree.filter.Peek(); got != "f01" {
		t.Fatalf("filter %q", got)
	}
	if items := r.treeItems(); !slices.Contains(items, "f010.txt") {
		t.Fatalf("the rows of the filter are not shown: %v", items)
	}
}

func TestTreeFilterScrollsTheTreeToTheTop(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 200)
	r := newRig(t, entries)
	tree, ok := r.tt.AccessByRole(ui.RoleList, treeLabel)
	if !ok {
		t.Fatal("no tree")
	}
	r.scroll(tree, treeScrollDown)
	r.settle()
	if first, _ := r.v.tree.list.Visible(); first == 0 {
		t.Fatal("the tree did not scroll")
	}
	input, _ := r.tt.Find(filterLabel)
	r.tt.ClickAt(input.Center())
	r.tt.Type("f1")
	r.settle()
	if first, _ := r.v.tree.list.Visible(); first != 0 {
		t.Fatalf("the filtered tree starts at row %d", first)
	}
}

func TestOnlyFilesNearTheViewportBuildDiffs(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	const files = 600
	entries := testEntries(t, files)
	r := newRig(t, entries)
	if built := r.v.Stats.Built; built == 0 || built > 6 {
		t.Fatalf("built %d diffs for the first screen of %d files", built, files)
	}
	list, _ := r.tt.AccessByRole(ui.RoleList, "Diffs of Changes")
	for range 60 {
		r.scroll(list, 2000)
		r.tt.Frame()
	}
	if held := r.v.Held(); held > MaxHeld {
		t.Errorf("held %d diffs, the bound is %d", held, MaxHeld)
	}
	if r.v.Stats.Built >= files {
		t.Errorf("built %d diffs", r.v.Stats.Built)
	}
}

func TestLargeFilesWaitForLoadDiff(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 2)
	entries[0].Adds = LargeDiffLines + 1
	r := newRig(t, entries)
	if r.v.files[entries[0].Key].state != nil {
		t.Fatal("a large diff was built")
	}
	if err := r.tt.Click(loadDiffLabel); err != nil {
		t.Fatalf("no %s: %v", loadDiffLabel, err)
	}
	r.settle()
	if r.v.files[entries[0].Key].state == nil {
		t.Error("Load Diff did not build the diff")
	}
}

func TestBinaryFilesStartCollapsed(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 2)
	entries[1].Binary, entries[1].Patch = true, nil
	r := newRig(t, entries)
	if r.v.isOpen(&entries[1]) {
		t.Error("a binary file starts expanded")
	}
}

func pngData(t testing.TB) string {
	t.Helper()
	var buf bytes.Buffer
	if err := png.Encode(&buf, image.NewNRGBA(image.Rect(0, 0, 4, 3))); err != nil {
		t.Fatal(err)
	}
	return buf.String()
}

func TestImageFilesShowTheComparison(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 2)
	data := pngData(t)
	entries[1].Path, entries[1].Key, entries[1].Binary, entries[1].Patch = "logo.png", "logo.png", true, nil
	entries[1].Load = func(context.Context, bool) (string, string, error) { return "", data, nil }
	r := newRig(t, entries)
	t.Cleanup(r.v.Close)
	if !r.v.isOpen(&entries[1]) {
		t.Fatal("an image diff starts collapsed")
	}
	r.v.Reveal("logo.png")
	r.settle()
	if r.v.files["logo.png"].media == nil {
		t.Fatal("the image diff has no comparison")
	}
	if _, ok := r.tt.Find("File comparison"); !ok || r.tt.HasText(string(viewer.ErrBinary)) {
		t.Errorf("texts: %q", r.tt.Texts())
	}
	if n := r.v.hunkCount(1); n != 0 {
		t.Errorf("hunks of an image diff = %d", n)
	}
}

func TestOtherBinaryFilesShowANote(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 1)
	entries[0].Patch = nil
	entries[0].Load = func(context.Context, bool) (string, string, error) { return "", "a\x00b", nil }
	r := newRig(t, entries)
	r.settle()
	f := r.v.files[entries[0].Key]
	if !errors.As(f.err, new(Note)) || !r.tt.HasText(string(viewer.ErrBinary)) {
		t.Errorf("err %v, texts %q", f.err, r.tt.Texts())
	}
}

func TestChangeKeysStepThroughHunks(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 5)
	r := newRig(t, entries)
	r.tt.Key(0, ui.KeyF7)
	r.settle()
	if r.v.nav.Peek().key != "" {
		t.Fatalf("F7 without focus in the view aimed at %q", r.v.nav.Peek().key)
	}
	r.tt.Key(0, ui.KeyTab)
	r.settle()
	r.tt.Key(0, ui.KeyF7)
	r.settle()
	if r.v.nav.Peek().key != entries[0].Key {
		t.Fatalf("first F7 aimed at %q", r.v.nav.Peek().key)
	}
	r.tt.Key(0, ui.KeyF7)
	r.settle()
	if r.v.nav.Peek().key != entries[1].Key {
		t.Fatalf("second F7 aimed at %q", r.v.nav.Peek().key)
	}
	r.tt.Key(ui.Shift, ui.KeyF7)
	r.settle()
	if r.v.nav.Peek().key != entries[0].Key {
		t.Errorf("Shift+F7 aimed at %q", r.v.nav.Peek().key)
	}
}

func TestAltF5StepsThroughChanges(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 5)
	r := newRig(t, entries)
	r.tt.Key(0, ui.KeyTab)
	r.settle()
	r.tt.Key(ui.Alt, ui.KeyF5)
	r.settle()
	r.tt.Key(ui.Alt, ui.KeyF5)
	r.settle()
	if r.v.nav.Peek().key != entries[1].Key {
		t.Fatalf("second Alt+F5 aimed at %q", r.v.nav.Peek().key)
	}
	r.tt.Key(ui.Alt|ui.Shift, ui.KeyF5)
	r.settle()
	if r.v.nav.Peek().key != entries[0].Key {
		t.Errorf("Shift+Alt+F5 aimed at %q", r.v.nav.Peek().key)
	}
}

func TestNextFileButtonStepsThroughFiles(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 5)
	r := newRig(t, entries)
	if err := r.tt.Click("Next File"); err != nil {
		t.Fatal(err)
	}
	r.settle()
	if got := r.v.Top(); got != entries[1].Key {
		t.Errorf("Next File moved to %q", got)
	}
}

func TestCaretFollowsTheChangeKeys(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 3)
	r := newRig(t, entries)
	if path, line, ok := r.v.Caret(); !ok || path != entries[0].Path || line != -1 {
		t.Fatalf("caret before navigation = %q %d %v", path, line, ok)
	}
	r.tt.Key(0, ui.KeyTab)
	r.settle()
	r.tt.Key(0, ui.KeyF7)
	r.tt.Key(0, ui.KeyF7)
	r.settle()
	if path, line, ok := r.v.Caret(); !ok || path != entries[1].Path || line != 0 {
		t.Errorf("caret after two F7 = %q %d %v, want %q 0", path, line, ok, entries[1].Path)
	}
}

func TestFocusGoesToTheRevealedDiff(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 3)
	r := newRig(t, entries)
	r.v.RevealPath(entries[1].Path)
	r.v.Focus()
	r.settle()
	if !r.v.Focused() || r.v.focus.caret != entries[1].Key {
		t.Errorf("focused %v in %q, want %q", r.v.Focused(), r.v.focus.caret, entries[1].Key)
	}
}

func TestNewSideLineMapsOldLines(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	hunks := []editor.DiffHunk{{OldStart: 1, OldEnd: 2, NewStart: 1, NewEnd: 4}, {OldStart: 3, OldEnd: 4, NewStart: 5, NewEnd: 5}}
	tests := []struct{ old, want int }{{0, 0}, {1, 1}, {2, 4}, {3, 5}, {4, 5}}
	for _, tt := range tests {
		got := newLineOf(hunks, tt.old)
		if got != tt.want {
			t.Errorf("old line %d maps to %d, want %d", tt.old, got, tt.want)
		}
	}
}

func BenchmarkScrollFrame(b *testing.B) {
	const (
		files     = 600
		wheelStep = 160
		turnAfter = 150
	)
	r := newRig(b, testEntries(b, files))
	list, _ := r.tt.AccessByRole(ui.RoleList, "Diffs of Changes")
	x, y := list.Bounds.X+list.Bounds.W/2, list.Bounds.Y+list.Bounds.H/2
	b.ResetTimer()
	for i := 0; i < b.N; i++ {
		step := float32(wheelStep)
		if i/turnAfter%2 == 1 {
			step = -wheelStep
		}
		r.tt.Scroll(ui.Point{X: x, Y: y}, 0, step)
		r.tt.Frame()
	}
	b.ReportMetric(float64(r.v.Held()), "held")
	b.ReportMetric(float64(r.v.Stats.Built), "built")
}

func TestCurrentPathIsTheTopFile(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	entries := testEntries(t, 30)
	r := newRig(t, entries)
	if _, ok := New().CurrentPath(); ok {
		t.Error("an empty view has a current file")
	}
	r.v.Reveal(entries[20].Key)
	r.settle()
	if got, ok := r.v.CurrentPath(); !ok || got != entries[20].Path {
		t.Errorf("CurrentPath = %q, %v, want %q", got, ok, entries[20].Path)
	}
}

func TestFilesFollowTheTreeOrderWithinEachSection(t *testing.T) {
	file := func(p string) Entry { return Entry{Key: p, Path: p, Fingerprint: "v1", Patch: patchFor(t, p, 1)} }
	section := Entry{Key: "section", Title: "Second", Section: func() {}}
	r := newRig(t, []Entry{file("c.go"), file("a/x.go"), file("b.go"), file("a/b/y.go"), section, file("z.go"), file("d/e.go")})
	var got []string
	for _, e := range r.v.Entries() {
		got = append(got, e.Key)
	}
	want := []string{"a/b/y.go", "a/x.go", "b.go", "c.go", "section", "d/e.go", "z.go"}
	if strings.Join(got, " ") != strings.Join(want, " ") {
		t.Fatalf("entries = %v, want %v", got, want)
	}
	r.tt.Frame()
	var rows []string
	for _, row := range r.v.tree.rows {
		rows = append(rows, row.name)
	}
	wantRows := []string{"a", "b", "y.go", "x.go", "b.go", "c.go", "Second", "d", "e.go", "z.go"}
	if strings.Join(rows, " ") != strings.Join(wantRows, " ") {
		t.Fatalf("tree rows = %v, want %v", rows, wantRows)
	}
}

func TestChangedFileKeepsItsDiffWhileItReloads(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	gate := make(chan struct{})
	load := func(newText string, wait chan struct{}) func(context.Context, bool) (string, string, error) {
		return func(context.Context, bool) (string, string, error) {
			if wait != nil {
				<-wait
			}
			return "old\n", newText, nil
		}
	}
	entry := Entry{Key: testFileName, Path: testFileName, Status: token.GitModified, Adds: 1, Dels: 1, Fingerprint: "v1", Load: load("first\n", nil)}
	r := newRig(t, []Entry{entry})
	settled := func() {
		for range 20 {
			r.tt.Frame()
		}
	}
	shows := func(text string) bool {
		d := r.v.File(testFileName).State()
		return d != nil && d.New != nil && d.New.String() == text
	}
	if !r.until(func() bool { return shows("first\n") }) {
		t.Fatal("the first diff did not show")
	}
	entry.Fingerprint, entry.Load = "v2", load("second\n", gate)
	r.v.SetEntries([]Entry{entry})
	settled()
	if _, loading := r.tt.AccessByRole(ui.RoleProgress, loadingLabel); loading {
		t.Error("the reload replaced the diff with a loading state")
	}
	if !shows("first\n") {
		t.Error("the old diff is gone while the new one loads")
	}
	close(gate)
	if !r.until(func() bool { return shows("second\n") }) {
		t.Error("the new diff did not show")
	}
}

func TestReloadingFileThatIsDroppedLoadsAgain(t *testing.T) {
	t.Parallel()
	ui.TakeTurn(t)
	gate := make(chan struct{})
	defer close(gate)
	entry := Entry{Key: testFileName, Path: testFileName, Status: token.GitModified, Adds: 1, Dels: 1, Fingerprint: "v1", Load: func(context.Context, bool) (string, string, error) {
		return "old\n", "first\n", nil
	}}
	r := newRig(t, []Entry{entry})
	if !r.until(func() bool { return r.v.File(testFileName).State() != nil }) {
		t.Fatal("the first diff did not show")
	}
	entry.Fingerprint, entry.Load = "v2", func(context.Context, bool) (string, string, error) {
		<-gate
		return "old\n", "second\n", nil
	}
	r.v.SetEntries([]Entry{entry})
	r.v.File(testFileName).drop()
	r.settle()
	if _, loading := r.tt.AccessByRole(ui.RoleProgress, loadingLabel); !loading {
		t.Error("a dropped file that reloads does not show the loading state")
	}
}
