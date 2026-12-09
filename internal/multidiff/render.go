package multidiff

import (
	"errors"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/filediff"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/findwidget"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/git/diffmode"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/viewer"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	loadDiffLabel    = "Load Diff"
	largeNote        = "Large diffs are not rendered by default."
	emptyNote        = "This file has no content changes."
	whitespaceNote   = "Only whitespace changed."
	loadingLabel     = "Loading diff"
	diffLabelPrefix  = "Diff of "
	diffsLabelPrefix = "Diffs of "
)

var (
	fillShape  = s.Of(s.Width(s.Fill), s.Height(s.Fill))
	growShape  = s.Of(s.Grow(1), s.Width(s.Fill), s.MinHeight(0))
	fullWidth  = s.Of(s.Width(s.Fill))
	mediaShape = s.Of(s.Width(s.Fill), s.Height(token.MediaDiffHeight.Px()))
	markShape  = s.Of(s.Position(s.Absolute), s.Left(0), s.Width(token.BorderWidth.Px()))
)

type processKey struct {
	requests, rev, mounts uint64
	wanted                bool
}

type bodyKind uint8

const (
	bodyNote bodyKind = iota
	bodyLarge
	bodyFailure
	bodyMedia
	bodyLoading
	bodyEmpty
	bodyDiff
)

type bodyKey struct {
	kind       bodyKind
	gen        int
	whitespace bool
	media      *viewer.Compare
	state      *editor.DiffState
	texts      diffmode.Texts
	layout     int
	wrap       bool
}

type driveKey struct {
	rev, tick uint64
	mode      git.WhitespaceMode
	live      *editor.Buffer
}

func (v *View) Render(o Options) {
	c := ui.Current()
	v.opts = o
	v.post = c.Post
	root := ui.Column().Key("multidiff").Style(fillShape)
	v.root = root
	size := root.Size()
	v.width = func() float32 { return size.Get().Width }
	root.OnShortcut(0, ui.KeyF7, func() { v.step(1) })
	root.OnShortcut(ui.Shift, ui.KeyF7, func() { v.step(-1) })
	root.OnShortcut(ui.Alt, ui.KeyF5, func() { v.step(1) })
	root.OnShortcut(ui.Alt|ui.Shift, ui.KeyF5, func() { v.step(-1) })
	ui.Watch(func() processKey {
		return processKey{requests: v.requests.Get(), rev: v.rev.Get(), mounts: v.mounts.Get(), wanted: v.focus.wanted.Get()}
	}, func(processKey, processKey) { v.queue() })
	ui.OnCleanup(func() { v.root, v.post = ui.Element{}, nil })
	root.Children(func() {
		v.toolbar(o)
		ui.Show(v.treeShown, func() {
			ui.Split(v.tree.width, v.sidebar, func() { v.stack(o) }).Reset(token.SidebarMinWidth.Px()).Style(growShape)
		}, func() { v.stack(o) })
	})
}

func (v *View) later(fn func()) {
	if v.post != nil {
		v.post(fn)
	}
}

func (v *View) queue() {
	if !v.queued && v.post != nil {
		v.queued = true
		v.post(v.process)
	}
}

func (v *View) process() {
	v.queued = false
	if v.revealPath != "" {
		if key, ok := v.keyOfPath(v.revealPath); ok {
			v.reveal, v.revealPath = key, ""
		}
	}
	if v.reveal != "" && v.list != nil && v.list.Valid() {
		if v.focus.wanted.Peek() {
			v.focus.key = v.reveal
		}
		v.currentRows()
		if i, ok := v.headerRow[v.reveal]; ok {
			v.list.ScrollTo(i, s.Start)
		}
		v.reveal = ""
	}
	if !v.focus.wanted.Peek() {
		return
	}
	if f := v.claimant(); f != nil {
		f.state.Focus()
		v.focus.key = ""
		v.focus.wanted.Set(false)
		v.Reveal(f.entry.Key)
	}
}

func (v *View) claimant() *File {
	if key := v.focus.key; key != "" {
		if f := v.files[key]; f != nil && f.shown {
			return f
		}
		return nil
	}
	for i := max(v.top.Peek(), 0); i < len(v.entries); i++ {
		if f := v.files[v.entries[i].Key]; f != nil && f.shown {
			return f
		}
	}
	return nil
}

func (v *View) header(f *File, o Options) {
	e := f.entry
	ui.DynamicOn(func() [2]int { return v.counts(f) }, func(n [2]int) {
		h := filediff.HeaderOptions{
			Path: e.Path, OldPath: e.OldPath, Status: e.Status, Adds: n[0], Dels: n[1],
			Open: func() bool {
				v.rev.Get()
				return v.isOpen(e)
			},
			OnToggle: func() { v.setOpen(e, !v.isOpen(e)) },
			Actions:  func() { v.actions(e, o) },
		}
		if o.Viewed != nil {
			h.Viewed = func() bool {
				v.rev.Get()
				return o.Viewed.IsViewed(o.Set, e)
			}
			h.OnViewed = func(on bool) {
				o.Viewed.SetViewed(o.Set, e, on)
				v.setOpen(e, !on)
			}
		}
		filediff.Header(h)
	})
}

func (v *View) counts(f *File) [2]int {
	e := f.entry
	if e.Adds == CountUnknown {
		f.rev.Get()
		if f.state != nil {
			adds, dels := f.state.Stats()
			return [2]int{adds, dels}
		}
	}
	return [2]int{e.Adds, e.Dels}
}

func (v *View) actions(e *Entry, o Options) {
	if e.Actions != nil {
		e.Actions()
	}
	if o.OpenFile != nil && e.Status != token.GitDeleted {
		action.IconButton(icons.File, "Open File", action.IconOptions{ID: "open-file"}).OnClick(func() { o.OpenFile(e.Path) })
	}
	c := ui.Current()
	action.IconButton(icons.Copy, "Copy Path", action.IconOptions{ID: "copy-path"}).OnClick(func() { c.WriteClipboard(e.Path) })
}

func (v *View) body(f *File, o Options) {
	f.mounted++
	f.used = v.nextUse()
	ui.OnCleanup(func() { f.mounted-- })
	ui.Watch(func() driveKey {
		k := driveKey{rev: f.rev.Get(), tick: v.tick.Get(), mode: diffmode.Session.Whitespace.Get()}
		if live := f.entry.Live; live != nil {
			k.live = live()
		}
		return k
	}, func(driveKey, driveKey) { v.drive(f, o) })
	ui.DynamicOn(func() *diffmode.Engine {
		f.rev.Get()
		return f.engine
	}, func(eng *diffmode.Engine) {
		if eng != nil {
			eng.Follow()
		}
	})
	filediff.Body(func() {
		ui.DynamicOn(func() bodyKey { return v.bodyKey(f, o) }, func(k bodyKey) { v.bodyOf(f, k, o) })
	})
}

func (v *View) drive(f *File, o Options) {
	e := f.entry
	if v.files[e.Key] != f || e.noted() || e.large() && !f.forced || f.err != nil {
		return
	}
	if e.Live != nil && f.ready && e.Live() != f.liveBuf {
		f.drop()
	}
	if !f.ready {
		v.request(f, o)
	}
	if f.media != nil {
		return
	}
	if f.ready && f.stale {
		f.engine.SetSource(f.source(o))
		f.stale = false
	}
	if !f.ready && !f.stale {
		return
	}
	if f.state != nil && (f.mode == diffmode.Session.Whitespace.Peek() || e.Patch == nil) {
		return
	}
	if !v.spend() {
		return
	}
	if f.engine != nil {
		f.engine.Close()
	}
	f.build(o)
	v.Stats.Built++
	v.evict()
}

func (v *View) spend() bool {
	if v.builds == 0 {
		v.later(func() {
			v.builds = 0
			bump(v.tick)
		})
	}
	if v.builds >= buildsPerFrame {
		return false
	}
	v.builds++
	return true
}

func (v *View) bodyKey(f *File, o Options) bodyKey {
	f.rev.Get()
	e := f.entry
	switch {
	case e.noted():
		return bodyKey{kind: bodyNote}
	case e.large() && !f.forced:
		return bodyKey{kind: bodyLarge}
	case f.err != nil:
		return bodyKey{kind: bodyFailure, gen: f.gen}
	case f.media != nil:
		return bodyKey{kind: bodyMedia, media: f.media}
	}
	d, eng := f.state, f.engine
	if d == nil || eng == nil || e.Patch == nil && !eng.Ready() {
		return bodyKey{kind: bodyLoading}
	}
	if len(d.Hunks()) == 0 && !d.Comparing() && !e.Whole {
		return bodyKey{kind: bodyEmpty, whitespace: diffmode.Session.Whitespace.Get() != git.WhitespaceNone}
	}
	return bodyKey{kind: bodyDiff, state: d, texts: eng.Texts(), layout: v.layout.Get(), wrap: wrapsOf(o, e)}
}

func wrapsOf(o Options, e *Entry) bool {
	if o.Configure == nil {
		return false
	}
	probe := new(editor.DiffState)
	o.Configure(probe, e.Path)
	return probe.Wrap
}

func (v *View) bodyOf(f *File, k bodyKey, o Options) {
	e := f.entry
	switch k.kind {
	case bodyNote:
		v.note(firstNonEmpty(e.Note, string(viewer.ErrBinary)))
	case bodyLarge:
		feedback.Empty(feedback.EmptyOptions{Title: largeNote, Action: loadDiffLabel, OnAction: func() {
			f.forced = true
			f.changed()
		}})
	case bodyFailure:
		v.failure(f, o)
	case bodyMedia:
		k.media.View().Style(mediaShape)
	case bodyLoading:
		v.placeholder(f, o)
	case bodyEmpty:
		if k.whitespace {
			v.note(whitespaceNote)
		} else {
			v.note(emptyNote)
		}
	default:
		v.diff(f, o)
	}
}

func firstNonEmpty(a, b string) string {
	if a != "" {
		return a
	}
	return b
}

func (v *View) note(text string) {
	feedback.Empty(feedback.EmptyOptions{Title: text})
}

func (v *View) failure(f *File, o Options) {
	var note Note
	if errors.As(f.err, &note) {
		v.note(string(note))
		return
	}
	feedback.Error("Cannot load the diff of "+f.entry.Path, f.err, func() {
		f.drop()
		v.request(f, o)
	})
}

func (v *View) placeholder(f *File, o Options) {
	e := f.entry
	ui.Column().Style(fullWidth, s.Height(v.placeholderHeight(f)), s.Overflow(s.Clip)).Children(func() {
		feedback.DiffSkeleton(loadingLabel, e.Adds, e.Dels, func(d *editor.DiffState) { v.configure(d, e, o) })
	})
}

func (v *View) configure(d *editor.DiffState, e *Entry, o Options) {
	d.Layout = editor.DiffLayout(v.layout.Peek())
	d.FitContent = true
	d.RenderFindBar = findwidget.Render
	if o.Configure != nil {
		o.Configure(d, e.Path)
	}
	if e.Whole {
		d.Layout, d.ExpandUnchanged = editor.DiffUnified, true
	}
}

func (v *View) diff(f *File, o Options) {
	e, d, eng := f.entry, f.state, f.engine
	v.configure(d, e, o)
	var el ui.Element
	v.pinFindBar(f, d, &el)
	if e.Mount != nil {
		e.Mount(d, eng)
	}
	ui.WatchFunc(func() []editor.DiffAnnotation {
		f.rev.Get()
		var base []editor.DiffAnnotation
		if annotate := f.entry.Annotations; annotate != nil {
			base = annotate(d)
		}
		return eng.Annotations(base)
	}, func(a, _ []editor.DiffAnnotation) {
		d.Annotations = a
		d.Refresh()
	}, nil)
	f.find = findTrack{side: d.ActiveSide(), caret: d.Cursor()}
	ui.Box().Style(fullWidth).Children(func() {
		el = editor.DiffView(d).Style(fullWidth).Label(diffLabelPrefix + e.Path)
		markY, markH := ui.NewSignal[float32](0), ui.NewSignal[float32](0)
		mark := ui.Box().Style(markShape, s.Top(markY.Get), s.Height(markH.Get)).AccessHidden(true)
		f.mark = func(y, h float32, align s.Alignment) {
			markY.Set(max(y, 0))
			markH.Set(h)
			mark.ScrollIntoView(ui.ScrollIntoViewOptions{Align: align})
		}
		v.selectionBar(f, d, el)
	})
	size := el.Size()
	ui.Watch(func() float32 { return size.Get().Height }, func(h, _ float32) {
		if h > 0 {
			f.height = h
		}
	})
	ui.Watch(el.FocusWithin, func(in, _ bool) {
		if in {
			v.focus.caret = f.entry.Key
		}
	})
	f.shown = true
	v.later(func() { bump(v.mounts) })
	ui.OnCleanup(func() { f.shown, f.mark = false, nil })
	v.followNav(f)
}

func (v *View) request(f *File, o Options) {
	e := f.entry
	if f.loading || f.ready {
		return
	}
	if e.Patch != nil {
		f.ready = true
		return
	}
	if e.Load == nil {
		return
	}
	f.gen++
	gen := f.gen
	f.loading, f.err = true, nil
	live := (*editor.Buffer)(nil)
	if e.Live != nil {
		live = e.Live()
	}
	f.liveBuf = live
	load, ctx, post, h, path := e.Load, o.Ctx, o.Post, o.Host, e.Path
	v.Stats.Loads++
	applog.Go(func() {
		oldText, newText, err := load(ctx, live != nil)
		post(func() {
			if gen != f.gen {
				return
			}
			var media *viewer.Compare
			if err == nil {
				media, err = viewer.OpenCompare(h, path, oldText, newText)
			}
			if notice, ok := errors.AsType[viewer.Notice](err); ok {
				err = Note(notice)
			}
			f.loading, f.err = false, err
			if err == nil {
				f.show(media)
				if media == nil {
					f.src = &diffmode.Source{Old: oldText, New: newText, Live: live}
				}
				f.ready = true
			}
			f.changed()
		})
	})
}

type summary struct{ files, adds, dels int }

func (v *View) summary() summary {
	v.rev.Get()
	var sm summary
	for i := range v.entries {
		e := &v.entries[i]
		if !e.isFile() {
			continue
		}
		sm.files++
		if e.Adds != CountUnknown {
			sm.adds += e.Adds
			sm.dels += e.Dels
		}
	}
	return sm
}
