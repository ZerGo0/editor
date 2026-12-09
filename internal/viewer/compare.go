package viewer

import (
	"bytes"
	"os"
	"path/filepath"
	"sync"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/host"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	originalLabel    = "Original"
	modifiedLabel    = "Modified"
	compareLabel     = "File comparison"
	compareLoading   = "Loading files"
	compareFailed    = "Cannot show the files"
	compareTempDir   = "editor-compare-*"
	compareDirMode   = 0o700
	compareFileMode  = 0o600
	lfsPointerPrefix = "version https://git-lfs.github.com/spec/v1"
	lfsPointerMax    = 1024
)

type Notice string

func (n Notice) Error() string { return string(n) }

const (
	ErrBinary     Notice = "This file is binary and has no text diff."
	ErrLFSPointer Notice = "This file is stored with Git LFS. Only its pointer is in the repository."
)

type Compare struct {
	h      host.Host
	kind   Kind
	sides  []compareSide
	err    error
	ready  *ui.Signal[bool]
	mu     sync.Mutex
	dir    string
	closed bool
}

var (
	compareShape = style.Of(style.Width(style.Fill), style.Height(style.Fill))
	sideShape    = style.Of(style.Grow(1), style.Basis(0), style.Height(style.Fill), style.MinWidth(0))
	sideDivider  = style.BorderWidth(0, 0, 0, token.BorderWidth.Px())
	sideHeader   = style.Of(style.Height(token.RowHeight.Px()), style.Padding(0, token.PadRow.Px()), style.NoShrink(true), style.Width(style.Fill), style.Align(style.Center))
	sideTitle    = style.Of(style.SingleLine(true), style.Shrink(1), style.MinWidth(0))
)

type compareSide struct {
	label string
	state *State
}

type compareFile struct {
	label, path string
}

func CompareKind(path string, versions ...string) Kind {
	kind := None
	for _, data := range versions {
		head := []byte(data[:min(len(data), binarySniffSize)])
		if k := Detect(path, head); k.ReplacesEditor() {
			kind = k
		}
		if kind.Compares() {
			return kind
		}
	}
	return kind
}

func (k Kind) Compares() bool {
	switch k {
	case Image, Video, Audio, PDF:
		return true
	}
	return false
}

func OpenCompare(h host.Host, path, oldData, newData string) (*Compare, error) {
	kind := CompareKind(path, oldData, newData)
	switch {
	case !kind.ReplacesEditor():
		return nil, nil
	case !kind.Compares() || h == nil:
		return nil, ErrBinary
	case isLFSPointer(oldData) || isLFSPointer(newData):
		return nil, ErrLFSPointer
	}
	cmp := &Compare{h: h, kind: kind, ready: ui.NewSignal(false)}
	applog.Go(func() {
		dir, files, err := writeVersions(path, oldData, newData)
		cmp.mu.Lock()
		cmp.dir = dir
		closed := cmp.closed
		cmp.mu.Unlock()
		if closed {
			removeDir(dir)
			return
		}
		h.Update(func() { cmp.open(files, err) })
	})
	return cmp, nil
}

func isLFSPointer(data string) bool {
	return len(data) <= lfsPointerMax && bytes.HasPrefix([]byte(data), []byte(lfsPointerPrefix))
}

func writeVersions(path, oldData, newData string) (string, []compareFile, error) {
	dir, err := os.MkdirTemp("", compareTempDir)
	if err != nil {
		return "", nil, err
	}
	var files []compareFile
	for _, v := range []struct{ label, data string }{{originalLabel, oldData}, {modifiedLabel, newData}} {
		if v.data == "" {
			continue
		}
		side := filepath.Join(dir, v.label)
		file := filepath.Join(side, filepath.Base(path))
		if err := os.Mkdir(side, compareDirMode); err != nil {
			return dir, nil, err
		}
		if err := os.WriteFile(file, []byte(v.data), compareFileMode); err != nil {
			return dir, nil, err
		}
		files = append(files, compareFile{label: v.label, path: file})
	}
	return dir, files, nil
}

func (cmp *Compare) open(files []compareFile, err error) {
	cmp.mu.Lock()
	closed := cmp.closed
	cmp.mu.Unlock()
	if closed {
		return
	}
	cmp.err = err
	if err == nil {
		for _, f := range files {
			s := newState(cmp.h, f.path, cmp.kind, Options{})
			s.pane = s.filePane()
			cmp.sides = append(cmp.sides, compareSide{label: f.label, state: s})
		}
	}
	cmp.ready.Set(true)
}

func (cmp *Compare) View() ui.Element {
	p := token.Of()
	return ui.Row().Style(compareShape, style.Background(p.Layer.Editor)).Role(ui.RoleGroup).Label(compareLabel).Children(func() {
		ui.DynamicOn(cmp.ready.Get, func(ready bool) {
			switch {
			case cmp.err != nil:
				detail.Failed(compareFailed, cmp.err, nil)
			case !ready:
				detail.Loading(compareLoading)
			default:
				for i, side := range cmp.sides {
					cmp.side(i, side)
				}
			}
		})
	})
}

func (cmp *Compare) side(i int, side compareSide) {
	p := token.Of()
	col := ui.Column().Key(side.label).Style(sideShape)
	if i > 0 {
		col.Style(sideDivider, style.BorderColor(p.Border.Default))
	}
	col.Children(func() {
		ui.Row().Style(sideHeader).Children(func() {
			design.Text(func() string { return joinInfo(side.label, side.state.pane.info()) }, token.TextCaption).Style(sideTitle)
		})
		side.state.pane.body()
	})
}

func (cmp *Compare) Close() {
	cmp.mu.Lock()
	closed, dir := cmp.closed, cmp.dir
	cmp.closed = true
	cmp.mu.Unlock()
	if closed {
		return
	}
	for _, side := range cmp.sides {
		side.state.Close()
	}
	removeDir(dir)
}

func removeDir(dir string) {
	if dir != "" {
		_ = os.RemoveAll(dir)
	}
}
