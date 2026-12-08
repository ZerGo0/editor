package viewer

import (
	"time"

	"github.com/ZerGo0/editor/internal/host"
	"github.com/egoist/mygo/ui"
)

const previewDebounce = 250 * time.Millisecond

type Preview struct {
	s       *State
	pane    previewPane
	text    func() string
	started bool
	seen    string
	cancel  func()
}

type previewPane interface {
	pane
	setText(text string)
}

func NewPreview(h host.Host, path string, text func() string, opts Options) *Preview {
	kind := Detect(path, nil)
	if !kind.Previewable() || text == nil {
		return nil
	}
	s := newState(h, path, kind, opts)
	var pane previewPane
	if kind == SVG {
		pane = newImageSurface(s, SVG, svgPreviewLabel)
	} else {
		pane = newMarkdownSurface(s)
	}
	s.pane = pane
	return &Preview{s: s, pane: pane, text: text}
}

func (p *Preview) View() ui.Element {
	c := ui.Current()
	ui.Watch(p.text, func(text, _ string) { p.follow(c, text) })
	ui.OnCleanup(p.stop)
	return p.s.View()
}

func (p *Preview) Focus() { p.s.Focus() }

func (p *Preview) FocusWithin() bool { return p.s.FocusWithin() }

func (p *Preview) Close() {
	p.stop()
	p.s.Close()
}

func (p *Preview) follow(c *ui.Context, text string) {
	p.stop()
	switch {
	case !p.started:
		p.started = true
		p.show(text)
	case text != p.seen:
		p.cancel = c.After(previewDebounce, func() {
			p.cancel = nil
			p.show(text)
		})
	}
}

func (p *Preview) show(text string) {
	p.seen = text
	p.pane.setText(text)
}

func (p *Preview) stop() {
	if p.cancel != nil {
		p.cancel()
		p.cancel = nil
	}
}
