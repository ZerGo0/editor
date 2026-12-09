package gitui

import (
	"fmt"
	"os"
	"path"
	"strings"
)

const (
	typeChangedCode = 'T'
	copiedCode      = 'C'
	headEditCodes   = "MRT"
)

type fileOpener interface {
	OpenFile(path string, preview, focus bool)
}

func (g *Git) openWorking(rel string, preview, focus bool) {
	abs := g.paths.abs(rel)
	if _, err := os.Stat(abs); err != nil {
		return
	}
	if o, ok := g.h.(fileOpener); ok {
		o.OpenFile(abs, preview, focus)
		return
	}
	g.h.OpenAt(abs, -1, -1)
}

func (g *Git) openFiles(rows []changeRow) {
	for _, rel := range rowFilePaths(rows) {
		g.openWorking(rel, false, true)
	}
}

func (g *Git) openRowDiff(r changeRow) {
	g.openRowDiffWith(r, false, true)
}

func (g *Git) openRowDiffWith(r changeRow, preview, focus bool) {
	name := path.Base(r.file.Path)
	switch {
	case !g.settings.Peek().OpenDiffOnClick || r.untracked() || r.group == groupChanges && r.file.WorkTree == codeAdded:
		g.openWorking(r.file.Path, preview, focus)
	case r.group == groupMerge:
		if _, err := os.Stat(g.paths.abs(r.file.Path)); err != nil {
			g.openMergeTool(r.file.Path)
			return
		}
		g.openWorking(r.file.Path, preview, focus)
	case r.code() == codeDeleted:
		g.openRevisionFile(headRev, r.file.Path, name+" (Deleted)", preview, focus)
	case r.group == groupStaged && (r.file.Index == codeAdded || r.file.Index == copiedCode):
		g.openRevisionFile(indexRev, r.file.Path, name+" (Index)", preview, focus)
	case r.group == groupStaged:
		g.openDiffWith(diffSource{kind: diffStaged, path: r.file.Path, oldPath: r.file.OrigPath}, preview, focus)
	default:
		g.openDiffWith(diffSource{kind: diffWorkTree, path: r.file.Path}, preview, focus)
	}
}

func (g *Git) openRowChanges(rows []changeRow) {
	for _, r := range rows {
		g.openRowDiff(r)
	}
}

func headSource(r changeRow) (rev, rel string, ok bool) {
	switch {
	case r.group == groupStaged && strings.IndexByte(headEditCodes, r.file.Index) >= 0:
		if r.file.OrigPath != "" {
			return headRev, r.file.OrigPath, true
		}
		return headRev, r.file.Path, true
	case r.group != groupChanges:
		return "", "", false
	case r.file.WorkTree == typeChangedCode:
		return headRev, r.file.Path, true
	case r.file.WorkTree == codeModified && isChanged(r.file.Index):
		return indexRev, r.file.Path, true
	case r.file.WorkTree == codeModified:
		return headRev, r.file.Path, true
	}
	return "", "", false
}

func (g *Git) openHEADFile(r changeRow) {
	name := path.Base(r.file.Path)
	rev, rel, ok := headSource(r)
	if !ok {
		g.h.Notify(fmt.Sprintf("HEAD version of \"%s\" is not available.", name))
		return
	}
	g.openRevisionFile(rev, rel, name+" (HEAD)", false, true)
}
