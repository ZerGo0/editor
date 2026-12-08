package finder

import (
	"bytes"
	"os"
	"unicode/utf8"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/picker"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	previewMaxBytes  = 1 << 20
	binarySniffBytes = 8000
	msgNoPreview     = "Select a file or match to preview it"
	msgLoading       = "Loading preview..."
	msgTooLarge      = "The file is too large to preview"
	msgBinary        = "The file is not text"
	msgUnreadable    = "Cannot read the file"
)

type preview struct {
	env     Env
	st      *ui.Signal[*editor.State]
	title   *ui.Signal[string]
	message *ui.Signal[string]
	pending *ui.Signal[bool]
	busy    *ui.Signal[bool]
	shown   string
	want    previewKey
	gen     int
	wait    func()
}

type previewKey struct {
	path       string
	start, end editor.Pos
	ranged     bool
}

func newPreview(env Env) preview {
	return preview{env: env, st: ui.NewSignal[*editor.State](nil), title: ui.NewSignal(""), message: ui.NewSignal(msgNoPreview),
		pending: ui.NewSignal(false), busy: ui.NewSignal(false)}
}

func (p *preview) clear() {
	p.gen++
	p.loaded()
	p.st.Set(nil)
	p.title.Set("")
	p.message.Set(msgNoPreview)
	p.shown, p.want = "", previewKey{}
}

func (p *preview) loading() {
	p.stopWait()
	p.busy.Set(false)
	p.pending.Set(true)
	p.wait = ui.Current().After(token.SpinnerDelay, func() {
		p.wait = nil
		p.busy.Set(true)
	})
}

func (p *preview) loaded() {
	p.stopWait()
	p.pending.Set(false)
	p.busy.Set(false)
}

func (p *preview) stopWait() {
	if p.wait != nil {
		p.wait()
		p.wait = nil
	}
}

func (p *preview) shownMessage() string {
	busy, pending, st, message := p.busy.Get(), p.pending.Get(), p.st.Get(), p.message.Get()
	switch {
	case busy:
		return msgLoading
	case pending && st == nil:
		return ""
	}
	return message
}

func (p *preview) pane(layout *ui.Signal[picker.Layout], results *picker.ResultsState) {
	picker.Preview(p.st.Get, picker.PreviewOptions{Label: previewLabel, Title: p.title.Get, Message: p.shownMessage, Busy: p.busy.Get, Layout: layout, Results: results})
}

func (p *preview) show(loc Location) {
	if loc.Path == "" {
		if p.want != (previewKey{}) || p.message.Peek() == "" {
			p.clear()
		}
		return
	}
	key := previewKey{path: loc.Path, start: loc.Start, end: loc.End, ranged: loc.HasRange}
	if key == p.want {
		return
	}
	p.want = key
	p.gen++
	if st := p.st.Peek(); st != nil && p.shown == loc.Path {
		p.loaded()
		reveal(st, loc)
		return
	}
	gen := p.gen
	p.loading()
	if buf := p.env.Host.Buffer(loc.Path); buf != nil {
		p.build(gen, loc, buf.String(), "")
		return
	}
	applog.Go(func() {
		text, message := ReadPreview(loc.Path)
		p.env.Host.Update(func() { p.build(gen, loc, text, message) })
	})
}

func (p *preview) build(gen int, loc Location, text, message string) {
	if gen != p.gen {
		return
	}
	p.loaded()
	p.shown = loc.Path
	p.title.Set(p.relative(loc.Path))
	if message != "" {
		p.st.Set(nil)
		p.message.Set(message)
		return
	}
	buf := editor.NewBuffer(text)
	buf.SetLanguage(p.env.Host.Language(loc.Path, text))
	st := &editor.State{Buffer: buf, ReadOnly: true}
	p.env.Host.ConfigureEditor(st, loc.Path)
	st.NoFolding, st.NoActiveLine = true, true
	reveal(st, loc)
	p.st.Set(st)
}

func (p *preview) relative(path string) string {
	return relTo(p.env.Host.RootDir(), path)
}

func reveal(st *editor.State, loc Location) {
	if !loc.HasRange {
		return
	}
	buf := st.Buffer
	if loc.Start.Line >= buf.LineCount() {
		return
	}
	st.GoTo(loc.Start)
	end := loc.End
	if end.Line >= buf.LineCount() {
		end = loc.Start
	}
	st.Select(buf.Offset(loc.Start), buf.Offset(end))
}

func ReadPreview(path string) (text, message string) {
	info, err := os.Stat(path)
	if err != nil || !info.Mode().IsRegular() {
		return "", msgUnreadable
	}
	if info.Size() > previewMaxBytes {
		return "", msgTooLarge
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return "", msgUnreadable
	}
	if bytes.IndexByte(data[:min(len(data), binarySniffBytes)], 0) >= 0 || !utf8.Valid(data) {
		return "", msgBinary
	}
	return string(data), ""
}
