package gitui

import (
	"context"
	"fmt"
	"path"

	"github.com/egoist/mygo"
)

const (
	irreversibleTracked    = "\n\nThis is IRREVERSIBLE!\nYour current working set will be FOREVER LOST if you proceed."
	trashFailedMessage     = "Failed to delete using the Trash. Do you want to permanently delete instead?"
	moveToTrashLabel       = "Move to Trash"
	deleteFileLabel        = "Delete File"
	untrackedForeverOne    = "\n\nThis is IRREVERSIBLE!\nThis file will be FOREVER LOST if you proceed."
	untrackedForeverMany   = "\n\nThis is IRREVERSIBLE!\nThese files will be FOREVER LOST if you proceed."
	trashRestoreOneDetail  = "You can restore this file from the Trash."
	trashRestoreManyDetail = "You can restore these files from the Trash."
)

func splitUntracked(rows []changeRow) (tracked, untracked []changeRow) {
	for _, r := range rows {
		if r.untracked() {
			untracked = append(untracked, r)
		} else {
			tracked = append(tracked, r)
		}
	}
	return tracked, untracked
}

func allRestorable(rows []changeRow) bool {
	for _, r := range rows {
		if r.group != groupChanges || r.file.WorkTree != codeDeleted {
			return false
		}
	}
	return true
}

func deleteAllLabel(n int) string {
	if n == 1 {
		return deleteFileLabel
	}
	return fmt.Sprintf("Delete All %d Files", n)
}

func trackedQuestion(rows []changeRow) question {
	n, name := len(rows), path.Base(rows[0].file.Path)
	switch {
	case allRestorable(rows) && n == 1:
		return question{message: fmt.Sprintf("Are you sure you want to restore '%s'?", name), action: "Restore File"}
	case allRestorable(rows):
		return question{message: fmt.Sprintf("Are you sure you want to restore ALL %d files?", n), action: fmt.Sprintf("Restore All %d Files", n)}
	case n == 1:
		return question{message: fmt.Sprintf("Are you sure you want to discard changes in '%s'?", name), action: "Discard File"}
	}
	return question{message: fmt.Sprintf("Are you sure you want to discard ALL changes in %d files?", n) + irreversibleTracked, action: fmt.Sprintf("Discard All %d Files", n)}
}

func untrackedQuestion(rows []changeRow, toTrash bool) question {
	n := len(rows)
	warning := ""
	if !toTrash {
		warning = untrackedForeverMany
		if n == 1 {
			warning = untrackedForeverOne
		}
	}
	q := question{message: fmt.Sprintf("Are you sure you want to DELETE the %d untracked files?", n) + warning}
	if n == 1 {
		q.message = fmt.Sprintf("Are you sure you want to DELETE the following untracked file: '%s'?", path.Base(rows[0].file.Path)) + warning
	}
	switch {
	case !toTrash:
		q.action = deleteAllLabel(n)
	case n == 1:
		q.action, q.detail = moveToTrashLabel, trashRestoreOneDetail
	default:
		q.action, q.detail = moveToTrashLabel, trashRestoreManyDetail
	}
	return q
}

func mixedQuestion(tracked, untracked []changeRow, toTrash bool) question {
	u := untrackedQuestion(untracked, toTrash)
	nt := len(tracked)
	text := fmt.Sprintf("\n\nAre you sure you want to discard ALL changes in %d files?", nt)
	yesTracked := fmt.Sprintf("Discard All %d Tracked Files", nt)
	if nt == 1 {
		text = fmt.Sprintf("\n\nAre you sure you want to discard changes in '%s'?", path.Base(tracked[0].file.Path))
		yesTracked = "Discard 1 Tracked File"
	}
	return question{
		message: u.message + " " + u.detail + text + irreversibleTracked,
		actions: []string{yesTracked, fmt.Sprintf("Discard All %d Files", nt+len(untracked))},
	}
}

func (g *Git) rollback(rows []changeRow) {
	if len(rows) == 0 {
		return
	}
	tracked, untracked := splitUntracked(rows)
	toTrash := g.settings.Get().DiscardUntrackedToTrash
	switch {
	case len(untracked) == 0:
		g.confirm(trackedQuestion(tracked), func() { g.discard(rows) })
	case len(tracked) == 0:
		g.confirm(untrackedQuestion(untracked, toTrash), func() { g.discard(rows) })
	default:
		g.choose(mixedQuestion(tracked, untracked, toTrash), func(i int) {
			if i == 0 {
				g.discard(tracked)
				return
			}
			g.discard(rows)
		})
	}
}

func (g *Git) discard(rows []changeRow) {
	p := planRollback(rows)
	win, toTrash := g.h.Window(), g.settings.Get().DiscardUntrackedToTrash
	g.doSimple("Discard", func(ctx context.Context, r repo) error {
		if err := r.UnstageFiles(ctx, p.unstage...); err != nil {
			return err
		}
		if err := r.Discard(ctx, p.discard...); err != nil {
			return err
		}
		return g.removeUntracked(ctx, r, win, toTrash, p.untracked)
	}, func() { g.reloadBuffers(append(p.discard, p.untracked...)) })
}

func (g *Git) removeUntracked(ctx context.Context, r repo, win *mygo.Window, toTrash bool, rels []string) error {
	if len(rels) == 0 {
		return nil
	}
	if toTrash && g.trashAll(rels) == nil {
		return nil
	}
	if toTrash && g.deps.ask(win, question{message: trashFailedMessage, action: deleteAllLabel(len(rels))}) == noChoice {
		return context.Canceled
	}
	return r.DiscardUntracked(ctx, rels...)
}

func (g *Git) trashAll(rels []string) error {
	for _, rel := range rels {
		if err := g.deps.trash(g.paths.abs(rel)); err != nil {
			return err
		}
	}
	return nil
}
