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
	state   *editor.State
	err     error
	loading bool
	gen     int
}

func (g *Git) openRevisionFile(rev, rel, title string, preview, focus bool) {
	if !g.ready() {
		return
	}
	t := &revisionFile{g: g, rev: rev, rel: rel}
	t.load()
	g.openView(revisionViewPrefix+rev+":"+rel, title, t.view, preview, focus)
}

func (t *revisionFile) load() {
	g := t.g
	t.gen++
	gen, r, rev, rel := t.gen, g.repo, t.rev, t.rel
	t.loading, t.err = true, nil
	applog.Go(func() {
		data, err := r.Show(g.ctx, rev, rel)
		if err == nil {
			err = checkText(data)
		}
		g.post(func() {
			if gen != t.gen {
				return
			}
			t.loading, t.err = false, err
			if err == nil {
				t.setup(string(data))
			}
		})
	})
}

func (t *revisionFile) setup(text string) {
	buf := editor.NewBuffer(text)
	buf.SetLanguage(t.g.h.Language(t.g.paths.abs(t.rel), text))
	t.state = &editor.State{Buffer: buf, ReadOnly: true, RenderFindBar: findwidget.Render}
}

func (t *revisionFile) view() {
	c := ui.Current()
	if t.g.unavailable() {
		return
	}
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
		switch {
		case t.err != nil && (errors.Is(t.err, errBinary) || errors.Is(t.err, errTooLarge)):
			emptyState("Cannot show the file", t.err.Error())
		case t.err != nil:
			errorState("Cannot load the file", t.err, t.load)
		case t.state == nil:
			feedback.Spinner("Loading file")
		default:
			t.g.h.ConfigureEditor(t.state, t.g.paths.abs(t.rel))
			// TODO(mygo 1.0): c.Key is gone: give an element its key with .Key(k), and keyed rows with ui.For
			editor.View(c.Key("editor"), t.state).Grow(1).FillWidth().MinHeight(0).Label(t.rel)
		}
	})
}
