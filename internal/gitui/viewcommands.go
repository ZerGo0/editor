package gitui

const (
	revealInExplorerCommand = "git.revealInExplorer"
	revealInOSCommand       = "git.revealFileInOS.mac"
)

var viewActions = []Action{
	{ID: "git.stage", Title: "Stage Changes", Category: category},
	{ID: "git.stageAll", Title: "Stage All Changes", Category: category},
	{ID: "git.stageAllMerge", Title: "Stage All Merge Changes", Category: category},
	{ID: "git.unstage", Title: "Unstage Changes", Category: category},
	{ID: "git.unstageAll", Title: "Unstage All Changes", Category: category},
	{ID: "git.clean", Title: "Discard Changes", Category: category},
	{ID: "git.cleanAll", Title: "Discard All Changes", Category: category},
	{ID: "git.openHEADFile", Title: "Open File (HEAD)", Category: category},
	{ID: "git.viewStagedChanges", Title: "Open Staged Changes", Category: category},
	{ID: "git.openChange", Title: "Open Changes", Category: category},
	{ID: "git.ignore", Title: "Add to .gitignore", Category: category},
	{ID: revealInExplorerCommand, Title: "Reveal in Explorer View", Category: category},
	{ID: revealInOSCommand, Title: "Reveal in Finder", Category: category},
}

func (g *Git) viewCommands(table map[string]func()) {
	table["git.stage"] = func() { g.withActiveRow(func(r changeRow) { g.stageRows([]changeRow{r}) }) }
	table["git.stageAll"] = func() { g.stageRows(changeGroups(g.snap.status)[groupChanges]) }
	table["git.stageAllMerge"] = func() { g.stageRows(changeGroups(g.snap.status)[groupMerge]) }
	table["git.unstage"] = g.unstageActive
	table["git.unstageAll"] = func() { g.unstage(rowPaths(changeGroups(g.snap.status)[groupStaged])...) }
	table["git.clean"] = func() {
		g.withActiveRow(func(r changeRow) {
			if r.group == groupChanges {
				g.rollback([]changeRow{r})
			}
		})
	}
	table["git.cleanAll"] = func() { g.rollback(changeGroups(g.snap.status)[groupChanges]) }
	table["git.openHEADFile"] = func() { g.withActiveRow(g.openHEADFile) }
	table["git.openChange"] = g.openChangeCommand
	table["git.viewStagedChanges"] = func() { g.openGroupChanges(groupStaged) }
	table["git.ignore"] = func() { g.ignoreActive(false) }
	table[revealInExplorerCommand] = func() { g.withActivePath(g.h.RevealInExplorer) }
	table[revealInOSCommand] = func() { g.withActivePath(g.deps.reveal) }
}

func (g *Git) openChangeCommand() {
	if r, ok := g.activeRow(); ok {
		g.openRowDiff(r)
		return
	}
	g.openGroupChanges(groupChanges)
}

func (g *Git) withActivePath(run func(abs string)) {
	if path := g.h.ActivePath(); path != "" {
		run(path)
	}
}

func (g *Git) activeRow() (changeRow, bool) {
	rel, ok := g.activeRel()
	if !ok {
		return changeRow{}, false
	}
	groups := changeGroups(g.snap.status)
	for _, gr := range []group{groupChanges, groupStaged, groupMerge} {
		for _, r := range groups[gr] {
			if r.file.Path == rel {
				return r, true
			}
		}
	}
	return changeRow{}, false
}

func (g *Git) withActiveRow(run func(r changeRow)) {
	if r, ok := g.activeRow(); ok {
		run(r)
	}
}

func (g *Git) unstageActive() {
	rel, ok := g.activeRel()
	if !ok {
		return
	}
	for _, r := range changeGroups(g.snap.status)[groupStaged] {
		if r.file.Path == rel {
			g.unstage(rel)
			return
		}
	}
}
