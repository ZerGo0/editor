package history

import (
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	listWidth     = 260
	revertLabel   = "Revert to This Version"
	emptyMessage  = "Versions are recorded each time the file is saved."
	selectMessage = "Select a version to compare it with the current text."
)

type page struct {
	path     *ui.Signal[string]
	stale    *ui.Signal[bool]
	gen      int
	loading  *ui.Signal[bool]
	err      *ui.Signal[error]
	versions *ui.Signal[[]Version]
	selected *ui.Signal[string]

	disk     *ui.Signal[*editor.Buffer]
	deleted  *ui.Signal[bool]
	wantHash string
	loaded   *ui.Signal[bool]
	oldText  string
	diffErr  *ui.Signal[error]
	diff     *ui.Signal[*editor.DiffState]
}

func newPage(path string) *page {
	return &page{
		path:     ui.NewSignal(path),
		stale:    ui.NewSignal(false),
		loading:  ui.NewSignal(false),
		err:      ui.NewSignalFunc[error](nil, nil),
		versions: ui.NewSignalFunc[[]Version](nil, nil),
		selected: ui.NewSignal(""),
		disk:     ui.NewSignal[*editor.Buffer](nil),
		deleted:  ui.NewSignal(false),
		loaded:   ui.NewSignal(false),
		diffErr:  ui.NewSignalFunc[error](nil, nil),
		diff:     ui.NewSignal[*editor.DiffState](nil),
	}
}

type versionRow struct {
	Version
	now time.Time
}

func versionKey(v Version) string {
	return v.Hash + v.Time.String()
}

func rowLabel(r versionRow) string {
	return strings.TrimSpace(r.Time.Local().Format(absoluteFmt) + " " + r.Label)
}

func (p *page) selectedVersion() (Version, bool) {
	key := p.selected.Get()
	for _, v := range p.versions.Get() {
		if versionKey(v) == key {
			return v, true
		}
	}
	return Version{}, false
}

func (p *page) selectedHash() string {
	v, _ := p.selectedVersion()
	return v.Hash
}

type pageKind int

const (
	pageReady pageKind = iota
	pageFailed
	pageLoading
	pageEmpty
)

type pageState struct {
	kind pageKind
	err  error
}

func (p *page) state() pageState {
	vs := p.versions.Get()
	switch {
	case p.err.Get() != nil:
		return pageState{kind: pageFailed, err: p.err.Get()}
	case p.loading.Get() && len(vs) == 0:
		return pageState{kind: pageLoading}
	case len(vs) == 0:
		return pageState{kind: pageEmpty}
	}
	return pageState{kind: pageReady}
}

type detailState struct {
	err      error
	diff     *editor.DiffState
	selected bool
}

func (p *page) detailState() detailState {
	if err := p.diffErr.Get(); err != nil {
		return detailState{err: err}
	}
	if d := p.diff.Get(); d != nil {
		return detailState{diff: d}
	}
	_, ok := p.selectedVersion()
	return detailState{selected: ok}
}

type pageData struct {
	versions []Version
	disk     string
	deleted  bool
}

func (u *UI) reload(p *page) {
	p.gen++
	p.loading.Set(true)
	p.err.Set(nil)
	p.stale.Set(false)
	gen, root, path := p.gen, u.h.RootDir(), p.path.Peek()
	open := u.h.Buffer(path) != nil
	applog.Go(func() {
		var d pageData
		vs, err := u.store.Versions(root, path)
		d.versions = vs
		if err == nil && !open {
			var content []byte
			content, err = os.ReadFile(path)
			if errors.Is(err, fs.ErrNotExist) {
				d.deleted, err = true, nil
			}
			d.disk = string(content)
		}
		u.h.Update(func() {
			if gen == p.gen {
				u.loadedPage(p, d, err)
			}
		})
	})
}

func (u *UI) loadedPage(p *page, d pageData, err error) {
	if err != nil {
		p.err.Set(err)
		p.loading.Set(false)
		return
	}
	keep := p.selectedHash()
	disk := editor.NewBuffer(d.disk)
	disk.SetLanguage(u.h.Language(p.path.Peek(), d.disk))
	selected := ""
	for _, v := range d.versions {
		if v.Hash == keep {
			selected = versionKey(v)
		}
	}
	if selected == "" && len(d.versions) > 0 {
		selected = versionKey(d.versions[0])
	}
	p.deleted.Set(d.deleted)
	p.disk.Set(disk)
	p.versions.Set(d.versions)
	p.selected.Set(selected)
	p.loading.Set(false)
}

func (u *UI) current(p *page) *editor.Buffer {
	if buf := u.h.Buffer(p.path.Get()); buf != nil {
		return buf
	}
	return p.disk.Get()
}

func (u *UI) syncSelection(p *page, hash string) {
	if hash == p.wantHash {
		return
	}
	p.wantHash = hash
	p.loaded.Set(false)
	p.diff.Set(nil)
	p.diffErr.Set(nil)
	if hash != "" {
		u.loadVersion(p, hash)
	}
}

func (u *UI) retryVersion(p *page) {
	p.wantHash = ""
	u.syncSelection(p, p.selectedHash())
}

type diffSource struct {
	cur    *editor.Buffer
	loaded bool
	diff   *editor.DiffState
}

func (u *UI) syncDiff(p *page, src diffSource) {
	if !src.loaded || src.cur == nil || (src.diff != nil && src.diff.New == src.cur) {
		return
	}
	old := editor.NewBuffer(p.oldText)
	old.SetLanguage(u.h.Language(p.path.Peek(), p.oldText))
	p.diff.Set(&editor.DiffState{Old: old, New: src.cur})
}

func (u *UI) loadVersion(p *page, hash string) {
	applog.Go(func() {
		data, err := u.store.Read(hash)
		u.h.Update(func() {
			if p.wantHash != hash {
				return
			}
			if err != nil {
				p.diffErr.Set(err)
				return
			}
			p.oldText = string(data)
			p.loaded.Set(true)
		})
	})
}

func (u *UI) pageView(p *page) {
	ui.Watch(p.stale.Get, func(stale, _ bool) {
		if stale {
			u.reload(p)
		}
	})
	ui.Watch(p.selectedHash, func(hash, _ string) { u.syncSelection(p, hash) })
	ui.Watch(func() diffSource {
		return diffSource{cur: u.current(p), loaded: p.loaded.Get(), diff: p.diff.Get()}
	}, func(src, _ diffSource) { u.syncDiff(p, src) })
	pal := token.Of()
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill), s.Background(pal.Layer.Editor)).Children(func() {
		ui.DynamicOn(p.state, func(st pageState) {
			switch st.kind {
			case pageFailed:
				detail.Failed("Cannot load history", st.err, func() { u.reload(p) })
			case pageLoading:
				detail.Loading("Loading history...")
			case pageEmpty:
				detail.Centered(func() {
					feedback.Empty(feedback.EmptyOptions{Icon: icons.History, Title: "No history yet", Message: emptyMessage})
				})
			default:
				ui.Split(u.split, func() { u.versionList(p) }, func() { u.detail(p) }).Reset(listWidth).Style(s.Width(s.Fill), s.Height(s.Fill))
			}
		})
	})
}

func (u *UI) versionList(p *page) {
	pal := token.Of()
	rows := ui.NewMemoFunc(func() []versionRow {
		now := u.now()
		vs := p.versions.Get()
		out := make([]versionRow, len(vs))
		for i, v := range vs {
			out[i] = versionRow{Version: v, now: now}
		}
		return out
	}, nil)
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill), s.Background(pal.Layer.SideBar)).Children(func() {
		pane.ViewTitle("Versions", pane.TitleOptions{})
		key := func(r versionRow) string { return versionKey(r.Version) }
		list.View(rows, key, list.ViewOptions[versionRow, string]{Label: "Versions", RowLabel: rowLabel, Select: p.selected}, func(r versionRow) list.Item {
			it := list.Item{
				Label:       absoluteTime(r.now, r.Time),
				Description: relativeTime(r.now, r.Time) + "  " + formatSize(r.Size),
				Icon:        icons.History,
			}
			if r.Label != "" {
				it.Trailing = func() { badge.Tag(r.Label, badge.TagOptions{Tone: token.ToneInfo}) }
			}
			return it
		})
	})
}

func (u *UI) detail(p *page) {
	ui.Column().Style(s.Width(s.Fill), s.Height(s.Fill)).Children(func() {
		u.toolbar(p)
		ui.DynamicOn(p.detailState, func(st detailState) {
			switch {
			case st.err != nil:
				detail.Failed("Cannot read this version", st.err, func() { u.retryVersion(p) })
			case st.diff != nil:
				u.h.ConfigureDiff(st.diff, p.path.Peek())
				editor.DiffView(st.diff).Style(s.Grow(1), s.Width(s.Fill))
			case !st.selected:
				detail.Centered(func() {
					feedback.Empty(feedback.EmptyOptions{Title: "Select a version", Message: selectMessage})
				})
			default:
				detail.Loading("Loading version...")
			}
		})
	})
}

func (u *UI) toolbar(p *page) {
	pal := token.Of()
	notReady := func() bool {
		_, ok := p.selectedVersion()
		return !ok || !p.loaded.Get()
	}
	title := func() string {
		v, ok := p.selectedVersion()
		if !ok {
			return "No version selected"
		}
		return filepath.Base(p.path.Get()) + " at " + absoluteTime(u.now(), v.Time)
	}
	ui.Row().Style(s.Height(token.ViewTitleHeight.Px()), s.NoShrink(true), s.Width(s.Fill), s.Padding(0, token.PadRow.Px(), 0, token.PadView.Px()), s.Gap(token.GapControl.Px()), s.Align(s.Center), s.Background(pal.Layer.Panel), s.BorderColor(pal.Border.Default), s.BorderWidth(0, 0, token.BorderWidth.Px(), 0)).
		Role(ui.RoleToolbar).Label("Version actions").Children(func() {
		design.Text(title, token.TextStrong).Style(s.SingleLine(true), s.Grow(1), s.MinWidth(0))
		ui.Show(p.deleted, func() {
			badge.Tag("File deleted", badge.TagOptions{Tone: token.ToneWarning})
		})
		action.Button(revertLabel, action.ButtonOptions{Small: true, Disabled: notReady}).OnClick(func() { u.revert(p) })
		action.Button("Copy", action.ButtonOptions{Variant: action.Ghost, Small: true, Disabled: notReady}).OnClick(func() {
			u.copyText(p.oldText)
			u.h.Notify("Copied the version text")
		})
		action.Button("Put Label...", action.ButtonOptions{Variant: action.Ghost, Small: true, Tooltip: "Label the Current Text"}).OnClick(func() {
			u.PutLabel(p.path.Peek())
		})
	})
}
