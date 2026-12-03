package gitui

import (
	"context"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"

	"github.com/egoist/mygo/ui"
)

const (
	ignoreFileMode = 0o644
	excludeDirMode = 0o755
	excludeDir     = "info"
	excludeFile    = "exclude"
)

func (g *Git) changeMenu(c *ui.Context, m *ui.Menu, e changeEntry) {
	if e.kind == entryGroup {
		g.groupMenu(m, e)
		return
	}
	rows := g.targets(e)
	busy := g.busy != ""
	merge, staged, changes := rowsIn(rows, groupMerge), rowsIn(rows, groupStaged), rowsIn(rows, groupChanges)
	file := e.kind == entryFile
	single := file && len(rows) == 1
	if file {
		if e.group != groupMerge && m.Item("Open Changes").Shortcut(showDiffMods, showDiffKey).Chosen() {
			g.openRowChanges(rows)
		}
		if m.Item("Open File").Shortcut(0, jumpToSourceKey).Chosen() {
			g.openFiles(rows)
		}
		if single && e.group != groupMerge && m.Item("Open File (HEAD)").Chosen() {
			g.openHEADFile(rows[0])
		}
		m.Separator()
	}
	if len(merge)+len(changes) > 0 && m.Item("Stage Changes").Disabled(busy).Chosen() {
		g.stageRows(append(merge, changes...))
	}
	if len(staged) > 0 && m.Item("Unstage Changes").Disabled(busy).Chosen() {
		g.unstage(rowPaths(staged)...)
	}
	if len(changes) > 0 && m.Item("Discard Changes").Disabled(busy).Chosen() {
		g.rollback(changes)
	}
	ignored := g.ignorePaths(e)
	if len(ignored) > 0 && m.Item("Add to .gitignore").Disabled(busy).Chosen() {
		g.addToIgnore(ignored...)
	}
	if file {
		m.Separator()
		if m.Item("Reveal in Finder").Chosen() {
			g.deps.reveal(g.paths.abs(rows[0].file.Path))
		}
		if m.Item("Reveal in Explorer View").Chosen() {
			g.h.RevealInExplorer(g.paths.abs(rows[0].file.Path))
		}
	}
	m.Separator()
	g.extraChangeItems(c, m, e, rows)
}

func (g *Git) groupMenu(m *ui.Menu, e changeEntry) {
	busy := g.busy != "" || len(e.rows) == 0
	switch e.group {
	case groupMerge:
		if m.Item("Stage All Merge Changes").Disabled(busy).Chosen() {
			g.stageRows(e.rows)
		}
	case groupStaged:
		if m.Item("Unstage All Changes").Disabled(busy).Chosen() {
			g.unstage(rowPaths(e.rows)...)
		}
	default:
		if m.Item("Discard All Changes").Disabled(busy).Chosen() {
			g.rollback(e.rows)
		}
		if m.Item("Stage All Changes").Disabled(busy).Chosen() {
			g.stageRows(e.rows)
		}
	}
	if g.changes.tree {
		m.Separator()
		if m.Item("Collapse All").Chosen() {
			g.changes.collapseGroup(e.group)
		}
	}
	m.Separator()
	if e.group == groupMerge {
		g.menuRun(m, "git.resolveConflicts", false)
		return
	}
	if paths := shelvable(e.rows); len(paths) > 0 && m.Item("Shelve Changes...").Disabled(g.busy != "").Chosen() {
		g.askShelve(paths)
	}
}

func (g *Git) extraChangeItems(c *ui.Context, m *ui.Menu, e changeEntry, rows []changeRow) {
	busy := g.busy != ""
	file := e.kind == entryFile
	single := file && len(rows) == 1
	if single && e.group == groupMerge {
		path := rows[0].file.Path
		if m.Item("Open Merge Editor").Chosen() {
			g.openMergeTool(path)
		}
		if m.Item("Accept Yours").Disabled(busy).Chosen() {
			g.acceptSide(path, true, false)
		}
		if m.Item("Accept Theirs").Disabled(busy).Chosen() {
			g.acceptSide(path, false, false)
		}
	}
	if paths := shelvable(append(rowsIn(rows, groupStaged), rowsIn(rows, groupChanges)...)); len(paths) > 0 && m.Item("Shelve Changes...").Disabled(busy).Chosen() {
		g.askShelve(paths)
	}
	if !single {
		return
	}
	r := rows[0]
	if r.group == groupChanges && m.Item("Add to .git/info/exclude").Chosen() {
		g.addToExclude(r.file.Path)
	}
	if m.Item("Show History").Disabled(r.untracked()).Chosen() {
		g.fileHistory(r.file.Path)
	}
	if m.Item("Copy Path").Chosen() {
		c.WriteClipboard(g.paths.abs(r.file.Path))
	}
	if m.Item("Copy Relative Path").Chosen() {
		c.WriteClipboard(r.file.Path)
	}
}

func (g *Git) ignorePaths(e changeEntry) []string {
	s := &g.changes
	entries := []changeEntry{e}
	if s.sel.Has(e.key) && s.sel.Len() > 1 {
		entries = entries[:0]
		for _, x := range s.entries {
			if s.sel.Has(x.key) {
				entries = append(entries, x)
			}
		}
	}
	var out []string
	for _, x := range entries {
		switch {
		case x.group != groupChanges:
		case x.kind == entryFile:
			out = append(out, x.rows[0].file.Path)
		case x.kind == entryDir:
			out = append(out, x.path)
		}
	}
	return out
}

func shelvable(rows []changeRow) []string {
	seen := map[string]bool{}
	var paths []string
	for _, r := range rows {
		if !r.untracked() && !seen[r.file.Path] {
			seen[r.file.Path] = true
			paths = append(paths, r.file.Path)
		}
	}
	return paths
}

func (g *Git) reloadBuffers(paths []string) {
	for _, rel := range paths {
		abs := g.paths.abs(rel)
		buf := g.h.Buffer(abs)
		if buf == nil {
			continue
		}
		data, err := os.ReadFile(abs)
		if err != nil {
			continue
		}
		buf.Reset(string(data))
	}
}

func (g *Git) addToIgnore(rels ...string) {
	g.doSimple("Add to .gitignore", func(_ context.Context, r repo) error {
		for _, rel := range rels {
			if err := appendIgnoreFile(filepath.Join(r.WorkDir(), ignoreFileName), rel); err != nil {
				return err
			}
		}
		return nil
	}, nil)
}

func (g *Git) addToExclude(rel string) {
	g.doSimple("Add to .git/info/exclude", func(_ context.Context, r repo) error {
		dir := filepath.Join(r.MetaDir(), excludeDir)
		if err := os.MkdirAll(dir, excludeDirMode); err != nil {
			return err
		}
		return appendIgnoreFile(filepath.Join(dir, excludeFile), rel)
	}, nil)
}

func appendIgnoreFile(file, rel string) error {
	data, err := os.ReadFile(file)
	if err != nil && !errors.Is(err, fs.ErrNotExist) {
		return fmt.Errorf("read %s: %w", file, err)
	}
	if err := os.WriteFile(file, []byte(appendIgnore(string(data), rel)), ignoreFileMode); err != nil {
		return fmt.Errorf("write %s: %w", file, err)
	}
	return nil
}

func (g *Git) acceptSide(rel string, ours, reloadConflicts bool) {
	g.doSimple("Resolve", func(ctx context.Context, r repo) error { return r.AcceptSide(ctx, rel, ours) }, func() {
		g.reloadBuffers([]string{rel})
		if reloadConflicts {
			g.loadConflicts()
		}
	})
}
