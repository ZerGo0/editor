package gitui

import (
	"fmt"
	"path/filepath"
)

type savePrompt struct {
	noun, gerund, save, anyway string
}

var (
	commitSavePrompt = savePrompt{noun: "commit", gerund: "committing", save: saveAndCommitLabel, anyway: commitChangesLabel}
	stashSavePrompt  = savePrompt{noun: "stash", gerund: "stashing", save: saveAndStashLabel, anyway: stashAnywayLabel}
)

func (g *Git) promptToSaveFiles(mode SaveBeforeCommit, p savePrompt, next func(saved bool, restage []string)) {
	if mode == SaveBeforeCommitNever {
		next(false, nil)
		return
	}
	staged := map[string]bool{}
	for _, f := range g.snap.status.Staged() {
		staged[f.Path] = true
	}
	onlyStaged := mode == SaveBeforeCommitStaged || len(staged) > 0
	var docs, restage []string
	for _, path := range g.h.UnsavedFiles() {
		rel, ok := g.paths.rel(path)
		if !ok || onlyStaged && !staged[rel] {
			continue
		}
		docs = append(docs, path)
		if staged[rel] {
			restage = append(restage, rel)
		}
	}
	if len(docs) == 0 {
		next(false, nil)
		return
	}
	q := question{
		message: fmt.Sprintf("There are %d unsaved files.", len(docs)),
		detail:  "Would you like to save them before " + p.gerund + "?",
		actions: []string{p.save, p.anyway},
	}
	if len(docs) == 1 {
		q.message = fmt.Sprintf("The following file has unsaved changes which won't be included in the %s if you proceed: %s.", p.noun, filepath.Base(docs[0]))
		q.detail = "Would you like to save it before " + p.gerund + "?"
	}
	g.choose(q, func(i int) {
		if i != 0 {
			next(false, nil)
			return
		}
		if g.h.SaveFiles(docs) {
			next(true, restage)
		}
	})
}
