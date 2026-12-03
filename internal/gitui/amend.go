package gitui

import (
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
)

const noCommitToAmend = "There is no commit to amend."

func (g *Git) toggleAmend() {
	if g.commit.amend {
		g.stopAmend()
	} else {
		g.startAmend()
	}
	g.focusCommit()
}

func (g *Git) startAmend() {
	g.commit.amend, g.commit.preAmend, g.commit.amendText = true, g.commit.message, ""
	if !g.ready() {
		return
	}
	r := g.repo
	applog.Go(func() {
		msg, err := r.LastCommitMessage(g.ctx)
		g.post(func() {
			if err == nil && g.commit.amend && g.messageUntyped() {
				g.commit.message, g.commit.amendText = msg, msg
			}
		})
	})
}

func (g *Git) messageUntyped() bool {
	m := g.commit.message
	return m == g.commit.preAmend && (strings.TrimSpace(m) == "" || m == g.commit.templateUsed)
}

func (g *Git) stopAmend() {
	g.commit.message = g.messageWithoutAmend()
	g.commit.amend, g.commit.preAmend, g.commit.amendText = false, "", ""
}

func (g *Git) messageWithoutAmend() string {
	if g.commit.amend && g.commit.amendText != "" && g.commit.message == g.commit.amendText {
		return g.commit.preAmend
	}
	return g.commit.message
}
