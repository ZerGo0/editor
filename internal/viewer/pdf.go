package viewer

import (
	"errors"
	"fmt"
	"os"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/host"
	"github.com/egoist/mygo"
	"github.com/egoist/mygo/ui"
)

const (
	pdfLabel          = "PDF document"
	pdfSpinnerLabel   = "Loading PDF"
	pdfUnavailableMsg = "The PDF could not be shown inside the editor. Open it in Preview instead."
)

type pdfSurface interface {
	show() ui.Element
	load(path string) error
	reload()
	close()
	onFinished(fn func())
	onFailed(fn func(error))
}

type webSurface struct{ view *mygo.WebView }

func newWebSurface(h host.Host) (pdfSurface, error) {
	win := h.Window()
	if win == nil {
		return nil, errors.New("no window to host a web view")
	}
	view, err := win.NewWebView(mygo.WebViewOptions{})
	if err != nil {
		return nil, err
	}
	return &webSurface{view: view}, nil
}

func (w *webSurface) show() ui.Element { return ui.WebView(w.view).Key("pdf") }

func (w *webSurface) load(path string) error { return w.view.Page().LoadFile(path) }

func (w *webSurface) reload() { w.view.Page().Reload() }

func (w *webSurface) close() { w.view.Destroy() }

func (w *webSurface) onFinished(fn func()) { w.view.Page().OnDidFinishLoad(fn) }

func (w *webSurface) onFailed(fn func(error)) {
	w.view.Page().OnDidFailLoad(func(e *mygo.LoadError) { fn(e) })
}

type pdfView struct {
	unavailable, err error
}

type pdfPane struct {
	s           *State
	open        func(h host.Host) (pdfSurface, error)
	web         pdfSurface
	unavailable *ui.Signal[error]
	err         *ui.Signal[error]
	loading     *ui.Signal[bool]
	size        int64
}

func newPDFPane(s *State, open func(h host.Host) (pdfSurface, error)) *pdfPane {
	p := &pdfPane{s: s, open: open, unavailable: ui.NewSignal[error](nil), err: ui.NewSignal[error](nil), loading: ui.NewSignal(false)}
	p.start()
	return p
}

func (p *pdfPane) start() {
	p.err.Set(nil)
	if info, err := os.Stat(p.s.path); err == nil {
		p.size = info.Size()
	}
	if p.web == nil {
		web, err := p.open(p.s.h)
		if err != nil {
			p.unavailable.Set(fmt.Errorf("web view: %w", err))
			return
		}
		web.onFinished(func() { p.s.publish(func() { p.loading.Set(false) }) })
		web.onFailed(func(err error) {
			p.s.publish(func() {
				p.loading.Set(false)
				p.err.Set(err)
			})
		})
		p.web = web
	}
	p.loading.Set(true)
	if err := p.web.load(p.s.path); err != nil {
		p.loading.Set(false)
		p.err.Set(err)
	}
}

func (p *pdfPane) reload() {
	p.err.Set(nil)
	if p.web == nil {
		p.start()
		return
	}
	p.loading.Set(true)
	p.web.reload()
}

func (p *pdfPane) pause() {}

func (p *pdfPane) close() {
	if p.web != nil {
		p.web.close()
		p.web = nil
	}
}

func (p *pdfPane) info() string { return joinInfo(formatSize(p.size), "PDF") }

func (p *pdfPane) controls() {
	action.Button("Open in Preview", action.ButtonOptions{Variant: action.Ghost, Small: true, ID: "open-preview"}).OnClick(p.s.openInPreview)
}

func (p *pdfPane) current() pdfView {
	return pdfView{unavailable: p.unavailable.Get(), err: p.err.Get()}
}

func (p *pdfPane) body() {
	ui.DynamicOn(p.current, func(v pdfView) {
		switch {
		case v.unavailable != nil:
			message("PDF preview is not available", v.unavailable.Error()+". "+pdfUnavailableMsg, "", nil)
		case v.err != nil:
			detail.Failed("Cannot show this PDF", v.err, p.start)
		case p.web != nil:
			view := p.web.show().Style(mediaShape).Label(pdfLabel)
			p.s.focusable(view)
			view.Children(func() {
				ui.Show(p.loading, func() { feedback.Spinner(pdfSpinnerLabel).Style(overlayShape) })
			})
		}
	})
}
