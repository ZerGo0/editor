package gitui

import (
	"fmt"
	"time"

	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/multidiff"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	skeletonCommits  = 10
	subjectWordsMin  = 3
	subjectWordsSpan = 4
	pathSeparator    = "/"
	statusUnchanged  = '.'

	mergeSkeletonLead     = 8
	mergeSkeletonConflict = 3
)

var (
	skeletonCodes  = []byte{codeModified, codeModified, codeAdded, codeModified, codeDeleted, codeUntracked}
	skeletonCounts = []int{3, 1, 5, 2, 4, 1}
)

func boxedSkeleton(label string, item func(i int) list.Item) {
	boxFrame(func() { list.Skeleton(label, list.SkeletonRows, item) })
}

func placeholderWord(i int) string { return feedback.Placeholder(i, 1) }

func placeholderPath(i int) string { return placeholderWord(i+1) + pathSeparator + placeholderWord(i) }

func placeholderSubject(i int) string {
	return feedback.Placeholder(i, subjectWordsMin+i%subjectWordsSpan)
}

func placeholderOID(i int) string { return fmt.Sprintf("%040x", i+1) }

func placeholderTime(now time.Time, i int) time.Time { return now.Add(-time.Duration(i+1) * time.Hour) }

func placeholderCommits(now time.Time) []git.Commit {
	commits := make([]git.Commit, skeletonCommits)
	for i := range commits {
		commits[i] = git.Commit{OID: placeholderOID(i), Subject: placeholderSubject(i), Author: placeholderWord(i + 2), AuthorTime: placeholderTime(now, i)}
		if i+1 < len(commits) {
			commits[i].Parents = []string{placeholderOID(i + 1)}
		}
	}
	return commits
}

func filesSkeleton(label string) ui.Element {
	return list.Skeleton(label, list.SkeletonRows, func(i int) list.Item {
		return changedFileItem(placeholderPath(i), skeletonCodes[i%len(skeletonCodes)], nil)
	})
}

func placeholderStatus() *git.Status {
	st := &git.Status{Files: make([]git.FileStatus, list.SkeletonRows)}
	for i := range st.Files {
		f := git.FileStatus{Path: placeholderPath(i), Index: statusUnchanged, WorkTree: skeletonCodes[i%len(skeletonCodes)]}
		if f.WorkTree == codeUntracked {
			f.Index = codeUntracked
		}
		st.Files[i] = f
	}
	return st
}

func (g *Git) changesSkeleton(label string) {
	entries := flattenChanges(changeGroups(placeholderStatus()), g.changes.tree.Peek(), g.changes.sort.Peek(), nil)
	feedback.Skeleton(label, func() {
		g.commitBox()
		list.Rows(len(entries), func(i int) list.Item { return g.changeItem(entries[i]) })
	})
}

func placeholderEntries() []multidiff.Entry {
	entries := make([]multidiff.Entry, list.SkeletonRows)
	for i := range entries {
		p := placeholderPath(i)
		entries[i] = multidiff.Entry{Key: p, Path: p, Status: gitStatus(skeletonCodes[i%len(skeletonCodes)]),
			Adds: skeletonCounts[i%len(skeletonCounts)], Dels: skeletonCounts[(i+1)%len(skeletonCounts)]}
	}
	return entries
}

func (t *patchTab) skeleton() {
	if t.placeholder == nil {
		t.placeholder = t.g.newDiffView()
		t.placeholder.SetEntries(placeholderEntries())
	}
	feedback.Skeleton("Loading changes", func() { t.placeholder.Render(t.options()) }).Style(style.Grow(1))
}

func placeholderMerge() (base, ours, theirs string) {
	lead := feedback.SkeletonCode(0, mergeSkeletonLead, feedback.SkeletonBase)
	tail := feedback.SkeletonCode(mergeSkeletonLead+mergeSkeletonConflict, feedback.SkeletonCodeLines-mergeSkeletonLead-mergeSkeletonConflict, feedback.SkeletonBase)
	side := func(version int) string {
		return lead + feedback.SkeletonCode(mergeSkeletonLead, mergeSkeletonConflict, version) + tail
	}
	return side(feedback.SkeletonBase), side(feedback.SkeletonOld), side(feedback.SkeletonNew)
}

func (t *mergeTool) skeleton() {
	if t.placeholder == nil {
		t.placeholder = newMergeTool(t.g, t.rel, "")
		t.placeholder.rebasing = t.rebasing
		t.placeholder.setup(placeholderMerge())
	}
	feedback.Skeleton("Loading conflict", func() {
		t.placeholder.toolbar()
		t.placeholder.panes()
	}).Style(style.Grow(1))
}

func (g *Git) graphSkeleton() {
	commits := placeholderCommits(ui.Current().Now())
	rows := git.Lanes(commits)
	gw := graphWidth(rows)
	list.Skeleton("Loading commits", len(commits), func(i int) list.Item {
		return g.graphCommitItem(graphEntry{key: commits[i].OID, commit: commits[i], file: commitRow, lane: rows[i], width: gw})
	})
}

func todoSkeleton(label string) {
	options := todoOptions()
	boxFrame(func() {
		feedback.Skeleton(label, func() {
			for i := range list.SkeletonRows {
				choice := ui.NewSignal(string(git.ActionPick))
				todoRow().Key(i).Children(func() {
					todoRowContent(placeholderOID(i), func() string { return placeholderSubject(i) }, choice, options)
				})
			}
		})
	})
}

func pushSkeleton(label string) {
	c := ui.Current()
	pushColumns(func() {
		pushColumn(func() {
			list.Skeleton(label, list.SkeletonRows, func(i int) list.Item {
				return pushCommitItem(git.Commit{OID: placeholderOID(i), Subject: placeholderSubject(i), Author: placeholderWord(i), AuthorTime: placeholderTime(c.Now(), i)})
			})
		})
		pushColumn(func() { filesSkeleton(label) })
	})
}
