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

func (g *Git) changeMenu(m *ui.Menu, e changeEntry) {
	if e.kind == entryGroup {
		g.groupMenu(m, e)
		return
	}
	rows := g.targets(e)
	busy := g.busy.Get() != ""
	merge, staged, changes := rowsIn(rows, groupMerge), rowsIn(rows, groupStaged), rowsIn(rows, groupChanges)
	file := e.kind == entryFile
	single := file && len(rows) == 1
	if file {
		// TODO(mygo 1.0): Chosen() is gone: run the code in .OnClick(func() { … })
		if e.group != groupMerge && m.Item("Open Changes").Shortcut(showDiffMods, showDiffKey).Chosen() {
			g.openRowChanges(rows)
		}
		m.Item("Open File").Shortcut(0, jumpToSourceKey).OnClick(func() {
			g.openFiles(rows)
		})
		// TODO(mygo 1.0): Chosen() is gone: run the code in .OnClick(func() { … })
		if single && e.group != groupMerge && m.Item("Open File (HEAD)").Chosen() {
			g.openHEADFile(rows[0])
		}
		m.Separator()
	}
	// TODO(mygo 1.0): Chosen() is gone: run the code in .OnClick(func() { … })
	if len(merge)+len(changes) > 0 && m.Item("Stage Changes").Disabled(busy).Chosen() {
		g.stageRows(append(merge, changes...))
	}
	// TODO(mygo 1.0): Chosen() is gone: run the code in .OnClick(func() { … })
	if len(staged) > 0 && m.Item("Unstage Changes").Disabled(busy).Chosen() {
		g.unstage(rowPaths(staged)...)
	}
	// TODO(mygo 1.0): Chosen() is gone: run the code in .OnClick(func() { … })
	if len(changes) > 0 && m.Item("Discard Changes").Disabled(busy).Chosen() {
		g.rollback(changes)
	}
	ignored := g.ignorePaths(e)
	// TODO(mygo 1.0): Chosen() is gone: run the code in .OnClick(func() { … })
	if len(ignored) > 0 && m.Item("Add to .gitignore").Disabled(busy).Chosen() {
		g.addToIgnore(ignored...)
	}
	if file {
		m.Separator()
		m.Item("Reveal in Finder").OnClick(func() {
			g.deps.reveal(g.paths.abs(rows[0].file.Path))
		})
		m.Item("Reveal in Explorer View").OnClick(func() {
			g.h.RevealInExplorer(g.paths.abs(rows[0].file.Path))
		})
	}
	m.Separator()
	g.extraChangeItems(m, e, rows)
}

func (g *Git) groupMenu(m *ui.Menu, e changeEntry) {
	busy := g.busy.Get() != "" || len(e.rows) == 0
	switch e.group {
	case groupMerge:
		m.Item("Stage All Merge Changes").Disabled(busy).OnClick(func() {
			g.stageRows(e.rows)
		})
	case groupStaged:
		m.Item("Unstage All Changes").Disabled(busy).OnClick(func() {
			g.unstage(rowPaths(e.rows)...)
		})
	default:
		m.Item("Discard All Changes").Disabled(busy).OnClick(func() {
			g.rollback(e.rows)
		})
		m.Item("Stage All Changes").Disabled(busy).OnClick(func() {
			g.stageRows(e.rows)
		})
	}
	if g.changes.tree.Get() {
		m.Separator()
		m.Item("Collapse All").OnClick(func() {
			g.changes.collapseGroup(e.group)
		})
	}
	m.Separator()
	if e.group == groupMerge {
		g.menuRun(m, "git.resolveConflicts", false)
		return
	}
	// TODO(mygo 1.0): Chosen() is gone: run the code in .OnClick(func() { … })
	if paths := shelvable(e.rows); len(paths) > 0 && m.Item("Shelve Changes...").Disabled(g.busy.Get() != "").Chosen() {
		g.askShelve(paths)
	}
}

func (g *Git) extraChangeItems(m *ui.Menu, e changeEntry, rows []changeRow) {
	c := ui.Current()
	busy := g.busy.Get() != ""
	file := e.kind == entryFile
	single := file && len(rows) == 1
	if single && e.group == groupMerge {
		path := rows[0].file.Path
		m.Item("Open Merge Editor").OnClick(func() {
			g.openMergeTool(path)
		})
		m.Item("Accept Yours").Disabled(busy).OnClick(func() {
			g.acceptSide(path, true, false)
		})
		m.Item("Accept Theirs").Disabled(busy).OnClick(func() {
			g.acceptSide(path, false, false)
		})
	}
	// TODO(mygo 1.0): Chosen() is gone: run the code in .OnClick(func() { … })
	if paths := shelvable(append(rowsIn(rows, groupStaged), rowsIn(rows, groupChanges)...)); len(paths) > 0 && m.Item("Shelve Changes...").Disabled(busy).Chosen() {
		g.askShelve(paths)
	}
	if !single {
		return
	}
	r := rows[0]
	// TODO(mygo 1.0): Chosen() is gone: run the code in .OnClick(func() { … })
	if r.group == groupChanges && m.Item("Add to .git/info/exclude").Chosen() {
		g.addToExclude(r.file.Path)
	}
	m.Item("Show History").Disabled(r.untracked()).OnClick(func() {
		g.fileHistory(r.file.Path)
	})
	m.Item("Copy Path").OnClick(func() {
		c.WriteClipboard(g.paths.abs(r.file.Path))
	})
	m.Item("Copy Relative Path").OnClick(func() {
		c.WriteClipboard(r.file.Path)
	})
}

func (g *Git) ignorePaths(e changeEntry) []string {
	s := &g.changes
	entries := []changeEntry{e}
	if s.sel.Has(e.key) && s.sel.Len() > 1 {
		entries = entries[:0]
		for _, x := range s.entries() {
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
