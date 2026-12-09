package gitui

import (
	"errors"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/findwidget"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const revisionViewPrefix = "git-file:"

type revisionFile struct {
	g       *Git
	rev     string
	rel     string
	state   *ui.Signal[*editor.State]
	err     *ui.Signal[error]
	loading *ui.Signal[bool]
	gen     int
}

type revisionShown struct {
	loading bool
	state   *editor.State
}

func (g *Git) openRevisionFile(rev, rel, title string, preview, focus bool) {
	if !g.ready() {
		return
	}
	t := &revisionFile{g: g, rev: rev, rel: rel, state: ui.NewSignal[*editor.State](nil), err: ui.NewSignal[error](nil), loading: ui.NewSignal(false)}
	t.load()
	g.openView(revisionViewPrefix+rev+":"+rel, title, t.view, preview, focus, "")
}

func (t *revisionFile) load() {
	g := t.g
	t.gen++
	gen, r, rev, rel := t.gen, g.repo, t.rev, t.rel
	t.loading.Set(true)
	t.err.Set(nil)
	applog.Go(func() {
		data, err := r.Show(g.ctx, rev, rel)
		if err == nil {
			err = checkText(data)
		}
		g.post(func() {
			if gen != t.gen {
				return
			}
			t.loading.Set(false)
			t.err.Set(err)
			if err == nil {
				t.setup(string(data))
			}
		})
	})
}

func (t *revisionFile) setup(text string) {
	buf := editor.NewBuffer(text)
	buf.SetLanguage(t.g.h.Language(t.g.paths.abs(t.rel), text))
	t.state.Set(&editor.State{Buffer: buf, ReadOnly: true, RenderFindBar: findwidget.Render})
}

func (t *revisionFile) view() {
	ui.DynamicOn(t.g.unavailable, func(unavailable bool) {
		if unavailable {
			return
		}
		ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
			ui.DynamicOn(func() revisionShown { return revisionShown{loading: t.loading.Get(), state: t.state.Get()} }, func(k revisionShown) {
				err, st := t.err.Peek(), k.state
				switch {
				case err != nil && (errors.Is(err, errBinary) || errors.Is(err, errTooLarge)):
					emptyState("Cannot show the file", err.Error())
				case err != nil:
					errorState("Cannot load the file", err, t.load)
				case st == nil:
					feedback.Spinner("Loading file")
				default:
					t.g.h.ConfigureEditor(st, t.g.paths.abs(t.rel))
					editor.View(st).Style(s.Grow(1), s.Width(s.Fill), s.MinHeight(0)).Label(t.rel)
				}
			})
		})
	})
}
