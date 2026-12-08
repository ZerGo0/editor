package gitui

import "github.com/egoist/mygo/ui"

const (
	undoCommitCommand  = "git.undoCommit"
	rebaseAbortCommand = "git.rebaseAbort"
)

type commitVariant struct {
	id    string
	title string
	opts  commitOpts
}

var commitVariants = [][]commitVariant{
	{
		{"git.commit", "Commit", commitOpts{}},
		{"git.commitStaged", "Commit Staged", commitOpts{}},
		{"git.commitAll", "Commit All", commitOpts{all: true}},
	},
	{
		{"git.commitNoVerify", "Commit (No Verify)", commitOpts{noVerify: true}},
		{"git.commitStagedNoVerify", "Commit Staged (No Verify)", commitOpts{noVerify: true}},
		{"git.commitAllNoVerify", "Commit All (No Verify)", commitOpts{all: true, noVerify: true}},
	},
	{
		{"git.commitAmend", "Commit (Amend)", commitOpts{amend: true}},
		{"git.commitStagedAmend", "Commit Staged (Amend)", commitOpts{amend: true}},
		{"git.commitAllAmend", "Commit All (Amend)", commitOpts{all: true, amend: true}},
	},
	{
		{"git.commitAmendNoVerify", "Commit (Amend, No Verify)", commitOpts{amend: true, noVerify: true}},
		{"git.commitStagedAmendNoVerify", "Commit Staged (Amend, No Verify)", commitOpts{amend: true, noVerify: true}},
		{"git.commitAllAmendNoVerify", "Commit All (Amend, No Verify)", commitOpts{all: true, amend: true, noVerify: true}},
	},
	{
		{"git.commitSigned", "Commit (Signed Off)", commitOpts{signOff: true}},
		{"git.commitStagedSigned", "Commit Staged (Signed Off)", commitOpts{signOff: true}},
		{"git.commitAllSigned", "Commit All (Signed Off)", commitOpts{all: true, signOff: true}},
	},
	{
		{"git.commitSignedNoVerify", "Commit (Signed Off, No Verify)", commitOpts{signOff: true, noVerify: true}},
		{"git.commitStagedSignedNoVerify", "Commit Staged (Signed Off, No Verify)", commitOpts{signOff: true, noVerify: true}},
		{"git.commitAllSignedNoVerify", "Commit All (Signed Off, No Verify)", commitOpts{all: true, signOff: true, noVerify: true}},
	},
}

func commitActions() []Action {
	var out []Action
	for _, group := range commitVariants {
		for _, v := range group {
			out = append(out, Action{ID: v.id, Title: v.title, Category: category})
		}
	}
	return out
}

func (g *Git) commitCommands(table map[string]func()) {
	for _, group := range commitVariants {
		for _, v := range group {
			table[v.id] = func() { g.startCommit(v.opts) }
		}
	}
}

func (g *Git) commitMenu(m *ui.Menu) {
	busy := g.busy.Peek() != ""
	for i, group := range commitVariants {
		if group[0].opts.noVerify && !g.settings.Peek().AllowNoVerifyCommit {
			continue
		}
		if i > 0 {
			m.Separator()
		}
		for _, v := range group {
			g.menuRun(m, v.id, busy)
		}
		if i == 0 {
			g.menuRun(m, undoCommitCommand, busy)
			g.menuRun(m, rebaseAbortCommand, !g.rebasing())
		}
	}
}
