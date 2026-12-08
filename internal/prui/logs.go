package prui

import (
	"context"
	"fmt"
	"regexp"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/feedback"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

var ansiPattern = regexp.MustCompile("\x1b\\[[0-9;?]*[ -/]*[@-~]")

type logTab struct {
	name    string
	jobID   int64
	loading bool
	gen     int
	err     *ui.Signal[error]
	state   *ui.Signal[*editor.State]
}

type logKey struct {
	err   error
	state *editor.State
}

func stripANSI(s string) string {
	return ansiPattern.ReplaceAllString(s, "")
}

func (p *PRs) openLogs(d *prData, chk checkRow) {
	id := fmt.Sprintf("%s/log/%d", detailID(p.repo, d.number), chk.JobID)
	t := p.logs[id]
	if t == nil {
		t = &logTab{name: chk.Name, jobID: chk.JobID, err: ui.NewSignalFunc[error](nil, nil), state: ui.NewSignal[*editor.State](nil)}
		p.logs[id] = t
	}
	if t.state.Peek() == nil && !t.loading {
		p.loadLogs(t)
	}
	p.Host.OpenView(id, "Logs: "+chk.Name, func() { p.logView(t) })
}

func (p *PRs) loadLogs(t *logTab) {
	t.gen++
	gen := t.gen
	t.loading = true
	t.err.Set(nil)
	be, repo, job := p.be, p.repo, t.jobID
	applog.Go(func() {
		text, err := be.JobLogs(p.Ctx, repo, job)
		p.Post(func() {
			if gen != t.gen {
				return
			}
			t.loading = false
			if err != nil {
				t.err.Set(err)
				return
			}
			buf := editor.NewBuffer(strings.TrimRight(stripANSI(text), "\r\n"))
			t.state.Set(&editor.State{Buffer: buf, ReadOnly: true})
		})
	})
}

func (p *PRs) logView(t *logTab) {
	ui.Show(func() bool { return !p.Closed() }, func() {
		detail.Page(func() {
			ui.DynamicOn(func() logKey { return logKey{err: t.err.Get(), state: t.state.Get()} }, func(k logKey) {
				switch {
				case k.err != nil:
					detail.Centered(func() {
						feedback.Error("Cannot load the logs of "+t.name, k.err, func() { p.loadLogs(t) })
					})
				case k.state == nil:
					feedback.CodeSkeleton("Loading logs", feedback.SkeletonCodeLines, func(st *editor.State) { p.Host.ConfigureEditor(st, "") })
				default:
					p.Host.ConfigureEditor(k.state, "")
					editor.View(k.state).Style(s.Grow(1), s.Width(s.Fill)).Label("Logs of " + t.name)
				}
			})
		})
	})
}

func (p *PRs) runAction(d *prData, chk checkRow, action string) {
	repo, run := p.repo, chk.RunID
	p.Act(d.busy, "Updating the workflow run", "Cannot update the workflow run", func(ctx context.Context) (func(), error) {
		if err := p.be.RunAction(ctx, repo, run, action); err != nil {
			return nil, err
		}
		return func() {
			p.Host.Notify("Updated the workflow run of " + chk.Name)
			p.loadDetail(d)
		}, nil
	})
}
