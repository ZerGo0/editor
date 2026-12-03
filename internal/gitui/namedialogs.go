package gitui

import (
	"context"
	"fmt"
	"regexp"
	"strings"
)

const (
	branchNamePrompt = "Please provide a new branch name"
	tagNamePrompt    = "Please provide a tag name"
	tagMessagePrompt = "Please provide a message to annotate the tag"
	promptAction     = "OK"
	nameReplacement  = "-"
)

var (
	branchNameChars = regexp.MustCompile(`^\.|/\.|\.\.|~|\^|:|/$|\.lock$|\.lock/|\\|\*|\s|^\s*$|\.$|\[|\]$`)
	tagNameChars    = regexp.MustCompile(`^\.|/\.|\.\.|~|\^|:|/$|\.lock$|\.lock/|\\|\*|\s|^\s*$|\.$`)
	leadingDashes   = regexp.MustCompile("^-+")
)

func sanitizeBranchName(name string) string {
	name = strings.TrimSpace(name)
	if name == "" {
		return ""
	}
	return branchNameChars.ReplaceAllString(leadingDashes.ReplaceAllString(name, ""), nameReplacement)
}

func sanitizeRemoteName(name string) string {
	name = strings.TrimSpace(name)
	if name == "" {
		return ""
	}
	return branchNameChars.ReplaceAllString(name, nameReplacement)
}

func (g *Git) localBranchExists(name string) bool {
	for _, b := range g.snap.branches {
		if !b.Remote && b.Name == name {
			return true
		}
	}
	return false
}

func (g *Git) promptBranchName(initial string, then func(name string)) {
	g.h.Ask(branchNamePrompt, promptAction, initial, func(input string) error {
		name := sanitizeBranchName(input)
		if name == "" {
			return nil
		}
		if g.localBranchExists(name) {
			return fmt.Errorf("Branch \"%s\" already exists", name)
		}
		then(name)
		return nil
	})
}

func (g *Git) newBranch(target string) {
	g.newBranchNamed("", target)
}

func (g *Git) newBranchNamed(text, target string) {
	if !g.ready() {
		return
	}
	if target == "" {
		target = headRev
	}
	if name := sanitizeBranchName(text); name != "" {
		g.createBranch(name, target)
		return
	}
	g.promptBranchName("", func(name string) { g.createBranch(name, target) })
}

func (g *Git) createBranch(name, target string) {
	g.doSimple("Create Branch", func(ctx context.Context, r repo) error {
		return r.CreateBranch(ctx, name, target, true)
	}, g.headChanged)
}

func (g *Git) pickBranchFrom(text string) {
	g.openRefs(refSpec{
		title:       branchFromTitle,
		placeholder: "Select a ref to create the branch from",
		query:       refQuery{kinds: allRefKinds},
		withHead:    true,
		pick:        func(e branchEntry) { g.newBranchNamed(text, e.name) },
	})
}

func (g *Git) newTag(rev string) {
	if !g.ready() {
		return
	}
	g.h.Ask(tagNamePrompt, promptAction, "", func(input string) error {
		if input == "" {
			return nil
		}
		name := tagNameChars.ReplaceAllString(input, nameReplacement)
		g.post(func() { g.askTagMessage(name, rev) })
		return nil
	})
}

func (g *Git) askTagMessage(name, rev string) {
	g.h.Ask(tagMessagePrompt, promptAction, "", func(message string) error {
		g.doSimple("Create Tag", func(ctx context.Context, r repo) error { return r.CreateTag(ctx, name, rev, message) },
			func() {
				if g.log.started {
					g.log.reload()
				}
			})
		return nil
	})
}
