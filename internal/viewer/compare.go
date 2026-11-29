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
	ready  bool
	mu     sync.Mutex
	dir    string
	closed bool
}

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
	cmp := &Compare{h: h, kind: kind}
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
	cmp.ready, cmp.err = true, err
	if err != nil {
		return
	}
	for _, f := range files {
		s := newState(cmp.h, f.path, cmp.kind, Options{})
		s.pane = s.filePane()
		cmp.sides = append(cmp.sides, compareSide{label: f.label, state: s})
	}
}

func (cmp *Compare) View(c *ui.Context) ui.Element {
	p := token.Of(c)
	row := ui.Row(c).Fill().Background(p.Layer.Editor).Role(ui.RoleGroup).Label(compareLabel)
	row.Children(func() {
		switch {
		case cmp.err != nil:
			detail.Failed(c, compareFailed, cmp.err, nil)
		case !cmp.ready:
			detail.Loading(c, compareLoading)
		default:
			for i, side := range cmp.sides {
				cmp.side(c, i, side)
			}
		}
	})
	return row
}

func (cmp *Compare) side(c *ui.Context, i int, side compareSide) {
	p := token.Of(c)
	col := ui.Column(c.Key(side.label)).Grow(1).Basis(0).FillHeight().MinWidth(0)
	if i > 0 {
		col.BorderWidth(0, 0, 0, token.BorderWidth.Px()).BorderColor(p.Border.Default)
	}
	col.Children(func() {
		ui.Row(c).Height(token.RowHeight.Px()).Padding(0, token.PadRow.Px()).Shrink(0).FillWidth().AlignItems(ui.Center).Children(func() {
			design.Text(c, joinInfo(side.label, side.state.pane.info()), token.TextCaption).SingleLine().Shrink(1).MinWidth(0)
		})
		side.state.pane.body(c)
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
