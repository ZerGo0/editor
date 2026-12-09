package viewer

import (
	"net/url"
	"os"
	"path/filepath"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/markdown"
)

const (
	markdownLabel  = "Markdown preview"
	markdownScroll = "markdown-scroll"
)

var (
	webSchemes    = []string{"http://", "https://", "mailto:"}
	markdownShape = style.Of(style.Grow(1), style.Width(style.Fill), style.Padding(token.PadBarText.Px(), token.PadBarText.Px()))
)

type markdownPhase int

const (
	markdownShown markdownPhase = iota
	markdownFailed
	markdownLoading
	markdownEmpty
)

type markdownPane struct {
	s        *State
	opts     markdown.Options
	doc      *markdown.ViewElement
	source   *ui.Signal[string]
	loading  *ui.Signal[bool]
	err      *ui.Signal[error]
	gen      uint64
	fromFile bool
}

func newMarkdownPane(s *State) *markdownPane {
	p := newMarkdownSurface(s)
	p.fromFile = true
	p.load()
	return p
}

func newMarkdownSurface(s *State) *markdownPane {
	p := &markdownPane{s: s, source: ui.NewSignal(""), loading: ui.NewSignal(false), err: ui.NewSignal[error](nil)}
	p.opts = markdown.Options{
		Theme:     &markdown.Theme{FontSize: s.opts.PreviewSize, CodeFont: s.opts.FontFamily},
		OnLink:    p.link,
		LoadImage: markdown.FileImages(filepath.Dir(s.path)),
	}
	return p
}

func (p *markdownPane) setText(text string) { p.source.Set(text) }

func (p *markdownPane) load() {
	p.gen++
	gen := p.gen
	path := p.s.path
	p.loading.Set(true)
	p.err.Set(nil)
	applog.Go(func() {
		data, err := os.ReadFile(path)
		p.s.publish(func() {
			if gen != p.gen {
				return
			}
			p.loading.Set(false)
			if err != nil {
				p.err.Set(err)
				return
			}
			p.setText(string(data))
		})
	})
}

func (p *markdownPane) reload() {
	if p.fromFile {
		p.load()
	}
}

func (p *markdownPane) pause() {}

func (p *markdownPane) close() { p.gen++ }

func (p *markdownPane) controls() {}

func (p *markdownPane) info() string {
	if p.loading.Get() || p.err.Get() != nil {
		return ""
	}
	return joinInfo("Markdown", formatSize(int64(len(p.source.Get()))))
}

func (p *markdownPane) phase() markdownPhase {
	switch {
	case p.err.Get() != nil:
		return markdownFailed
	case p.loading.Get() && p.source.Get() == "":
		return markdownLoading
	case strings.TrimSpace(p.source.Get()) == "":
		return markdownEmpty
	}
	return markdownShown
}

func (p *markdownPane) body() {
	ui.DynamicOn(p.phase, func(phase markdownPhase) {
		switch phase {
		case markdownFailed:
			detail.Failed("Cannot read this file", p.err.Peek(), p.load)
		case markdownLoading:
			detail.Loading("Loading Markdown")
		case markdownEmpty:
			message("Nothing to preview", "Write some Markdown to see it here.", "", nil)
		default:
			ui.ScrollView().Key(markdownScroll).Style(markdownShape).Role(ui.RoleArticle).Label(markdownLabel).Children(func() {
				p.doc = markdown.View(p.source, &p.opts)
			})
		}
	})
}

func (p *markdownPane) link(target string) {
	switch {
	case strings.HasPrefix(target, "#"):
		if p.doc != nil {
			p.doc.ScrollToAnchor(target)
		}
	case hasWebScheme(target):
		if ui.SafeToOpen(target) {
			p.s.openURL(target)
		}
	default:
		p.openRelative(target)
	}
}

func hasWebScheme(target string) bool {
	lower := strings.ToLower(target)
	for _, scheme := range webSchemes {
		if strings.HasPrefix(lower, scheme) {
			return true
		}
	}
	return false
}

func (p *markdownPane) openRelative(target string) {
	ref, err := url.Parse(target)
	if err != nil || ref.Scheme != "" || ref.Path == "" {
		return
	}
	path := filepath.FromSlash(ref.Path)
	if !filepath.IsAbs(path) {
		path = filepath.Join(filepath.Dir(p.s.path), path)
	}
	if _, err := os.Stat(path); err != nil {
		p.s.h.ShowError("Cannot open "+target, err)
		return
	}
	p.s.h.OpenAt(path, 0, 0)
}
