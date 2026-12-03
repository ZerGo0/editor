package gitui

import (
	"context"
	"fmt"
	"path"
	"regexp"
)

var conflictMarkers = regexp.MustCompile(`(?m)^<{7}\s|^={7}$|^>{7}\s`)

type stagePlan struct {
	stage      []string
	unresolved []string
	deletions  []changeRow
}

func (g *Git) planStage(rows []changeRow) stagePlan {
	var p stagePlan
	for _, r := range rows {
		switch r.conflict() {
		case conflictDeletedByThem, conflictDeletedByUs:
			p.deletions = append(p.deletions, r)
		case conflictBothModified, conflictBothAdded:
			data, err := readFileLimited(g.paths.abs(r.file.Path))
			if err == nil && !conflictMarkers.Match(data) {
				p.stage = append(p.stage, r.file.Path)
			} else {
				p.unresolved = append(p.unresolved, r.file.Path)
			}
		default:
			p.unresolved = append(p.unresolved, r.file.Path)
		}
	}
	return p
}

func (g *Git) stageRows(rows []changeRow) {
	plan := g.planStage(rowsIn(rows, groupMerge))
	paths := append(rowPaths(rowsIn(rows, groupChanges)), plan.stage...)
	g.askDeletions(plan.deletions, nil, nil, func(keep, remove []string) {
		g.confirmUnresolved(plan.unresolved, func() {
			g.applyStage(append(append(paths, plan.unresolved...), keep...), remove)
		})
	})
}

func (g *Git) confirmUnresolved(unresolved []string, yes func()) {
	switch len(unresolved) {
	case 0:
		yes()
	case 1:
		g.confirm(question{message: fmt.Sprintf("Are you sure you want to stage %s with merge conflicts?", path.Base(unresolved[0])), action: "Yes"}, yes)
	default:
		g.confirm(question{message: fmt.Sprintf("Are you sure you want to stage %d files with merge conflicts?", len(unresolved)), action: "Yes"}, yes)
	}
}

func (g *Git) askDeletions(rows []changeRow, keep, remove []string, done func(keep, remove []string)) {
	if len(rows) == 0 {
		done(keep, remove)
		return
	}
	r := rows[0]
	name := path.Base(r.file.Path)
	q := question{
		message: fmt.Sprintf("File \"%s\" was deleted by them and modified by us.\n\nWhat would you like to do?", name),
		actions: []string{"Keep Our Version", "Delete File"},
	}
	if r.conflict() == conflictDeletedByUs {
		q.message = fmt.Sprintf("File \"%s\" was deleted by us and modified by them.\n\nWhat would you like to do?", name)
		q.actions[0] = "Keep Their Version"
	}
	g.choose(q, func(i int) {
		if i == 0 {
			keep = append(keep, r.file.Path)
		} else {
			remove = append(remove, r.file.Path)
		}
		g.askDeletions(rows[1:], keep, remove, done)
	})
}

func (g *Git) applyStage(add, remove []string) {
	if len(add)+len(remove) == 0 {
		return
	}
	g.doSimple("Stage", func(ctx context.Context, r repo) error {
		if err := r.StageFiles(ctx, add...); err != nil {
			return err
		}
		return r.Remove(ctx, remove...)
	}, nil)
}
