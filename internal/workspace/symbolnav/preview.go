package symbolnav

import (
	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/search/finder"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const msgNoPreview = "no preview available"

type previewState struct {
	st      *editor.State
	loading bool
	message string
}

type preview struct {
	env    Env
	state  *ui.Signal[previewState]
	path   string
	gen    int
	escape func()
}

func newPreview(env Env) *preview {
	return &preview{env: env, state: ui.NewSignal(previewState{})}
}

func (pv *preview) reset() {
	pv.gen++
	pv.path = ""
	pv.state.Set(previewState{})
}

func (pv *preview) show(res Result, f *finder.FileNode, current int, escape func()) {
	pv.gen++
	pv.escape = escape
	if st := pv.state.Peek().st; st != nil && pv.path == f.Path {
		pv.reveal(st, res, f, current)
		pv.state.Set(previewState{st: st})
		return
	}
	gen := pv.gen
	pv.path = f.Path
	if buf := pv.env.Host.Buffer(f.Path); buf != nil {
		pv.build(gen, res, f, current, buf.String(), "")
		return
	}
	pv.state.Set(previewState{loading: true})
	applog.Go(func() {
		text, message := finder.ReadPreview(f.Path)
		pv.env.Host.Update(func() { pv.build(gen, res, f, current, text, message) })
	})
}

func (pv *preview) build(gen int, res Result, f *finder.FileNode, current int, text, message string) {
	if gen != pv.gen {
		return
	}
	if message != "" {
		pv.state.Set(previewState{message: msgNoPreview})
		return
	}
	buf := editor.NewBuffer(text)
	buf.SetLanguage(pv.env.Host.Language(f.Path, text))
	st := &editor.State{Buffer: buf, ReadOnly: true}
	pv.env.Host.ConfigureEditor(st, f.Path)
	st.NoFolding, st.NoActiveLine = true, true
	st.OnInput = func(ev editor.InputEvent) bool {
		if ev.Kind != editor.InputKeyDown || ev.Key != ui.KeyEscape {
			return false
		}
		pv.escape()
		return true
	}
	pv.reveal(st, res, f, current)
	pv.state.Set(previewState{st: st})
}

func (pv *preview) reveal(st *editor.State, res Result, f *finder.FileNode, current int) {
	buf := st.Buffer
	var marks []editor.TextBackground
	for i := range f.Matches {
		loc := res.Location(f, i)
		if loc.Start.Line >= buf.LineCount() || loc.End.Line >= buf.LineCount() {
			continue
		}
		if st.Theme != nil {
			marks = append(marks, editor.TextBackground{Start: buf.Offset(loc.Start), End: buf.Offset(loc.End), Color: st.Theme.Occurrence})
		}
	}
	st.TextBackgrounds = marks
	st.Refresh()
	loc := res.Location(f, current)
	if loc.Start.Line >= buf.LineCount() || loc.End.Line >= buf.LineCount() {
		return
	}
	st.GoTo(loc.Start)
	st.Select(buf.Offset(loc.Start), buf.Offset(loc.End))
}
