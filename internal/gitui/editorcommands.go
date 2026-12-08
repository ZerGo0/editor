package gitui

import "github.com/ZerGo0/editor/internal/settings"

const (
	stageSelectedRangesCommand   = "git.stageSelectedRanges"
	unstageSelectedRangesCommand = "git.unstageSelectedRanges"
	revertSelectedRangesCommand  = "git.revertSelectedRanges"
)

var editorActions = []Action{
	{ID: stageSelectedRangesCommand, Title: "Stage Selected Ranges", Category: category},
	{ID: unstageSelectedRangesCommand, Title: "Unstage Selected Ranges", Category: category},
	{ID: revertSelectedRangesCommand, Title: "Revert Selected Ranges", Category: category},
	{ID: "git.diff.stageHunk", Title: stageBlockLabel, Category: category},
	{ID: "git.diff.stageSelection", Title: "Stage Selection", Category: category},
	{ID: "git.blame.toggleEditorDecoration", Title: "Toggle Git Blame Editor Decoration", Category: category},
	{ID: "git.blame.toggleStatusBarItem", Title: "Toggle Git Blame Status Bar Item", Category: category},
	{ID: showNextChangeCommand, Title: "Show Next Change"},
	{ID: showPreviousChangeCommand, Title: "Show Previous Change"},
}

func (g *Git) editorCommands(table map[string]func()) {
	table[stageSelectedRangesCommand] = g.stageSelectedRanges
	table[unstageSelectedRangesCommand] = g.unstageSelectedRanges
	table[revertSelectedRangesCommand] = g.revertSelectedRanges
	table["git.diff.stageHunk"] = g.diffStageHunk
	table["git.diff.stageSelection"] = g.diffStageSelection
	table["git.blame.toggleEditorDecoration"] = func() {
		g.h.UpdateSetting(settings.GitBlameEditorDecoration, !g.settings.Get().BlameDecoration)
	}
	table["git.blame.toggleStatusBarItem"] = func() {
		g.h.UpdateSetting(settings.GitBlameStatusBarItem, !g.settings.Get().BlameStatusBar)
	}
	table[showNextChangeCommand] = func() { g.stepChange(1) }
	table[showPreviousChangeCommand] = func() { g.stepChange(-1) }
}
