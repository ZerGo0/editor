package gitui

import (
	"context"
	"errors"
	"fmt"
	"os"
	"strings"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/dialog"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	shelfCapBytes   = 200 << 20
	bytesPerMB      = 1 << 20
	shelfNameFormat = "Shelved on Jan 2 15:04"
)

var errShelfName = errors.New("Enter a name for the shelved changes.")

type shelfState struct {
	listState[git.ShelfEntry]
	remove *ui.Signal[bool]
}

func newShelfState() shelfState {
	return shelfState{listState: newListState[git.ShelfEntry](false), remove: ui.NewSignal(true)}
}

type errShelfFull struct {
	used, need int64
}

func (e errShelfFull) Error() string {
	return fmt.Sprintf("The shelf is limited to %d MB. It uses %d MB and these changes need about %d MB. Delete old shelved changes first.",
		shelfCapBytes/bytesPerMB, e.used/bytesPerMB, e.need/bytesPerMB)
}

func checkShelfRoom(used, need int64) error {
	if used+need > shelfCapBytes {
		return errShelfFull{used: used, need: need}
	}
	return nil
}

func estimateShelf(root pathMap, paths []string) int64 {
	var total int64
	for _, rel := range paths {
		if info, err := os.Stat(root.abs(rel)); err == nil && info.Mode().IsRegular() {
			total += info.Size()
		}
	}
	return total
}

func (g *Git) changedTrackedPaths() []string {
	if g.status() == nil {
		return nil
	}
	seen := map[string]bool{}
	var paths []string
	add := func(files []git.FileStatus) {
		for _, f := range files {
			if !seen[f.Path] {
				seen[f.Path] = true
				paths = append(paths, f.Path)
			}
		}
	}
	add(g.status().Staged())
	add(g.status().Unstaged())
	return paths
}

func (g *Git) askShelve(paths []string) {
	if !g.ready() {
		return
	}
	if len(paths) == 0 {
		g.h.Notify("There are no tracked changes to shelve.")
		return
	}
	g.h.Ask("Shelve Changes", "Shelve", time.Now().Format(shelfNameFormat), func(name string) error {
		name = strings.TrimSpace(name)
		if name == "" {
			return errShelfName
		}
		if !g.h.SaveAllFiles() {
			return nil
		}
		need := estimateShelf(g.paths, paths)
		g.doSimple("Shelve", func(ctx context.Context, r repo) error {
			used, err := r.ShelfUsage()
			if err != nil {
				return err
			}
			if err := checkShelfRoom(used, need); err != nil {
				return err
			}
			_, err = r.Shelve(ctx, name, paths)
			return err
		}, func() {
			g.h.Notify("Shelved " + name)
			g.reloadBuffers(paths)
			if g.shelf.open.Peek() {
				g.loadShelf()
			}
		})
		return nil
	})
}

func (g *Git) openShelf() {
	if !g.ready() {
		return
	}
	s := &g.shelf
	s.reopen()
	s.remove.Set(true)
	g.loadShelf()
}

func (g *Git) loadShelf() {
	s := &g.shelf
	gen, r := s.begin(), g.repo
	applog.Go(func() {
		items, err := r.ShelfList()
		g.post(func() {
			if s.apply(gen, items, err) {
				s.clampSelection()
			}
		})
	})
}

type shelfKind int

const (
	shelfFailed shelfKind = iota
	shelfLoading
	shelfEmpty
	shelfShown
)

func (s *shelfState) kind() shelfKind {
	switch {
	case s.err.Get() != nil:
		return shelfFailed
	case s.loading.Get() && s.items.Get() == nil:
		return shelfLoading
	case len(s.items.Get()) == 0:
		return shelfEmpty
	}
	return shelfShown
}

func (g *Git) shelfDialog() {
	c := ui.Current()
	s := &g.shelf
	g.closeWhenUnavailable(s.open)
	modal(s.open, "Shelf", token.DialogWidthWide, func() {
		paragraph("The shelf keeps patches of chosen files in the editor. They are not stored in Git.")
		ui.DynamicOn(s.kind, func(k shelfKind) {
			switch k {
			case shelfFailed:
				errorState("Cannot load the shelf", s.err.Peek(), g.loadShelf)
			case shelfLoading:
				boxedSkeleton("Loading the shelf", func(i int) list.Item {
					return shelfItem(git.ShelfEntry{Name: placeholderSubject(i), Created: placeholderTime(c.Now(), i)}, nil)
				})
			case shelfEmpty:
				emptyState("The shelf is empty", "Shelve changes from the Source Control view to see them here.")
			default:
				boxedList(s.rows, listRowKey[git.ShelfEntry],
					list.ViewOptions[listRow[git.ShelfEntry], int]{Label: "Shelved Changes", Select: s.selected, RowLabel: func(r listRow[git.ShelfEntry]) string { return r.Item.Name }},
					func(r listRow[git.ShelfEntry]) list.Item { return shelfItem(r.Item, g.showShelf) }).
					OnKey(func(k ui.KeyEvent) bool {
						if !keyIs(k, 0, ui.KeyEnter) {
							return false
						}
						g.showShelf(s.selectedEntry())
						return true
					})
			}
		})
		unselected := func() bool { return !s.hasSelection() }
		unselectedOrBusy := func() bool { return !s.hasSelection() || g.isBusy() }
		action.Checkbox("Remove from the shelf after unshelve", s.remove, action.ChoiceOptions{})
		dialog.Actions(func() {
			button("Show Diff", unselected, func() { g.showShelf(s.selectedEntry()) })
			button("Delete", unselectedOrBusy, func() { g.deleteShelf(s.selectedEntry()) })
			design.Spacer()
			button("Close", nil, func() { s.open.Set(false) })
			action.Button("Unshelve", action.ButtonOptions{Variant: action.Primary, Disabled: unselectedOrBusy}).OnClick(func() { g.unshelve(s.selectedEntry(), s.remove.Peek()) })
		})
	})
}

func (s *shelfState) selectedEntry() git.ShelfEntry {
	e, _ := s.current()
	return e
}

func (g *Git) showShelf(e git.ShelfEntry) {
	if e.ID == "" {
		return
	}
	g.openPatchTab("git-shelf:"+e.ID, "Shelf: "+e.Name, func(ctx context.Context, r repo) ([]patchItem, error) {
		data, err := r.ShelfPatch(e.ID)
		if err != nil {
			return nil, err
		}
		fps, err := editor.ParsePatch(string(data))
		if err != nil {
			return nil, fmt.Errorf("shelf %s: %w", e.Name, err)
		}
		return filePatchItems(fps), nil
	})
}

func filePatchItems(fps []editor.FilePatch) []patchItem {
	items := make([]patchItem, 0, len(fps))
	for i := range fps {
		fp := fps[i]
		it := patchItem{title: fp.NewName, code: 'M', patch: &fp}
		switch {
		case fp.OldName == "":
			it.code = 'A'
		case fp.NewName == "":
			it.code, it.title = 'D', fp.OldName
		case fp.OldName != fp.NewName:
			it.code, it.detail = 'R', fp.OldName
		}
		if fp.Binary {
			it.patch, it.note = nil, errBinary.Error()
		}
		items = append(items, it)
	}
	return items
}

func (g *Git) unshelve(e git.ShelfEntry, remove bool) {
	g.shelf.open.Set(false)
	g.do(op{
		title:  "Unshelve",
		banner: true,
		run: func(ctx context.Context, r repo, _ func(string)) (git.OpResult, error) {
			return r.Unshelve(ctx, e.ID, remove)
		},
		done: func(res git.OpResult) {
			if !res.Stopped {
				g.h.Notify("Unshelved " + e.Name)
			}
			g.reloadAllBuffers()
		},
	})
}

func (g *Git) deleteShelf(e git.ShelfEntry) {
	g.confirm(question{
		message:     "Delete the shelved changes " + quoted(e.Name) + "?",
		detail:      "The patch is deleted from the shelf.",
		action:      "Delete",
		destructive: true,
	}, func() {
		g.doSimple("Delete Shelf", func(_ context.Context, r repo) error { return r.ShelfDelete(e.ID) }, g.loadShelf)
	})
}

func shelfItem(e git.ShelfEntry, show func(git.ShelfEntry)) list.Item {
	return list.Item{Label: e.Name, Icon: icons.Stash, Trailing: func() { c := ui.Current(); secondary(formatTime(e.Created, c.Now())).Style(style.SingleLine(true)) },
		OnDoubleClick: func() { show(e) }}
}
