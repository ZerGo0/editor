package multidiff

import (
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/git/diffmode"
	"github.com/ZerGo0/editor/internal/viewer"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

type File struct {
	entry   *Entry
	loading bool
	ready   bool
	err     error
	gen     int
	src     *diffmode.Source
	liveBuf *editor.Buffer
	state   *editor.DiffState
	engine  *diffmode.Engine
	media   *viewer.Compare
	mode    git.WhitespaceMode
	used    uint64
	height  float32
	mounted int
	shown   bool
	mark    func(y, h float32, align s.Alignment)
	sel     selectionTrack
	find    findTrack
	forced  bool
	stale   bool
	rev     *ui.Signal[uint64]
}

func newFile() *File {
	return &File{rev: ui.NewSignal[uint64](0), sel: selectionTrack{shown: ui.NewSignal(shownSelection{})}}
}

func (f *File) changed() { f.rev.Set(f.rev.Peek() + 1) }

func (f *File) State() *editor.DiffState { return f.state }

func (f *File) Err() error { return f.err }

func (f *File) Settled() bool { return f.state != nil || f.err != nil }

func (f *File) held() bool { return f.state != nil || f.src != nil || f.media != nil }

func (f *File) drop() {
	if f.engine != nil {
		f.engine.Close()
	}
	f.show(nil)
	f.gen++
	f.state, f.engine, f.src, f.liveBuf = nil, nil, nil, nil
	f.loading, f.ready, f.err, f.stale = false, false, nil, false
	f.changed()
}

func (f *File) show(media *viewer.Compare) {
	if f.media != nil {
		f.media.Close()
	}
	f.media = media
	if media != nil && f.engine != nil {
		f.engine.Close()
		f.state, f.engine, f.stale = nil, nil, false
	}
}

func (f *File) reload() {
	f.gen++
	f.src = nil
	f.loading, f.ready, f.err, f.stale = false, false, nil, true
	f.changed()
}

func (f *File) source(o Options) diffmode.Source {
	src := *f.src
	if o.Language != nil {
		src.Language = o.Language(f.entry.Path, src.New)
	}
	return src
}

func (f *File) build(o Options) {
	e := f.entry
	d := &editor.DiffState{RenderSeparator: separator, FitContent: true}
	f.mode = diffmode.Session.Whitespace.Peek()
	if e.Patch != nil {
		fp := diffmode.FilterPatch(*e.Patch, f.mode)
		d.SetPatch(fp)
		if d.New != nil && o.Language != nil {
			lang := o.Language(e.Path, d.New.String())
			d.New.SetLanguage(lang)
			if d.Old != nil {
				d.Old.SetLanguage(lang)
			}
		}
		f.engine = diffmode.NewEngine(o.Ctx, d, o.Post)
		f.engine.LineNumber = diffmode.PatchLineNumbers(fp)
		f.engine.Install(nil)
	} else {
		f.engine = diffmode.NewEngine(o.Ctx, d, o.Post)
		f.engine.Install(nil)
		f.engine.SetSource(f.source(o))
	}
	f.state = d
	if e.Setup != nil {
		e.Setup(d, f.engine)
	}
	f.changed()
}
