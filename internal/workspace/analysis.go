package workspace

import "time"

const analysisDelay = 250 * time.Millisecond

func (w *Workspace) analyzeSoon() {
	if w.analysisTimer != nil {
		w.analysisTimer.Stop()
	}
	if w.win == nil || !w.analysisEdited() {
		w.analyze()
		return
	}
	w.analysisTimer = time.AfterFunc(analysisDelay, func() {
		w.updateQuietly(func() bool {
			w.analyze()
			return false
		})
	})
}

func (w *Workspace) analysisEdited() bool {
	for path, d := range w.docs {
		if d.doc == nil || d.doc.Buffer == nil {
			continue
		}
		version := d.doc.Buffer.Version()
		if e := w.insights.problems[path]; e != nil && e.items != nil && e.version != version {
			return true
		}
		if e := w.symbols[path]; e != nil && e.syms != nil && e.version != version {
			return true
		}
	}
	return false
}

func (w *Workspace) analyze() {
	for _, g := range w.layout.Groups() {
		if t := g.ActiveTab(); t != nil && t.Editor != nil {
			w.scanSymbols(t)
		}
	}
	w.updateProblems()
}
