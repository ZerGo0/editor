package finder

import (
	"cmp"
	"context"
	"errors"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/fsutil"
	"github.com/ZerGo0/editor/internal/search/textsearch"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	flushInterval = 16 * time.Millisecond
	resultLimit   = 20000
)

type textRequest struct {
	Pattern    string
	MatchCase  bool
	WholeWord  bool
	Regex      bool
	Include    []string
	Exclude    []string
	NonProject bool
	Directory  string
	Limit      int
}

type textRun struct {
	env       Env
	rev       *ui.Signal[int]
	mu        sync.Mutex
	cancel    context.CancelFunc
	gen       int
	pending   []textsearch.FileResult
	spare     []textsearch.FileResult
	scheduled bool

	files     []*FileNode
	total     int
	truncated bool
	searching bool
	fresh     bool
	renewed   bool
	err       string
	matcher   *textsearch.Matcher
	pattern   string
	version   int
	running   textScope
	found     []string
	done      *textFiles
}

type textScope struct {
	root, directory, include, exclude          string
	matchCase, smartCase, ignoreFiles, project bool
	wholeWord, regex                           bool
}

type textFiles struct {
	scope   textScope
	pattern string
	paths   []string
}

func (r *textRun) stop() {
	if r.cancel != nil {
		r.cancel()
		r.cancel = nil
	}
	r.mu.Lock()
	r.gen++
	r.pending, r.scheduled = nil, false
	r.mu.Unlock()
	r.searching = false
}

func (r *textRun) changed() {
	r.rev.Set(r.rev.Peek() + 1)
}

func (r *textRun) live() *textRun {
	r.rev.Get()
	return r
}

func (r *textRun) clear() {
	r.files, r.total, r.truncated, r.err, r.matcher, r.pattern = nil, 0, false, "", nil, ""
	r.renewed = true
	r.version++
}

func (r *textRun) forget() {
	r.done = nil
}

func (r *textRun) reset() {
	r.stop()
	r.forget()
	if r.files != nil || r.err != "" || r.matcher != nil {
		r.clear()
	}
	r.changed()
}

func (r *textRun) takeRenewed() bool {
	renewed := r.renewed
	r.renewed = false
	return renewed
}

func (r *textRun) currentGen() int {
	r.mu.Lock()
	defer r.mu.Unlock()
	return r.gen
}

func (r *textRun) root() string {
	return r.env.Host.RootDir()
}

func patternMessage(err error) string {
	var pe *textsearch.PatternError
	if errors.As(err, &pe) {
		return pe.Err.Error()
	}
	return err.Error()
}

func (r *textRun) excludes(req textRequest) []string {
	excludes := slices.Clone(req.Exclude)
	if !req.NonProject {
		excludes = append(excludes, r.env.excludePatterns()...)
	}
	return excludes
}

func (r *textRun) scope(req textRequest) textScope {
	return textScope{
		root: r.root(), directory: req.Directory, include: strings.Join(req.Include, "\x00"), exclude: strings.Join(r.excludes(req), "\x00"),
		matchCase: req.MatchCase, smartCase: r.env.smartCase(), ignoreFiles: r.env.useIgnoreFiles(), project: !req.NonProject,
		wholeWord: req.WholeWord, regex: req.Regex,
	}
}

func (r *textRun) compile(req textRequest) (*textsearch.Matcher, error) {
	excludes := r.excludes(req)
	return textsearch.Compile(textsearch.Query{
		Pattern:   req.Pattern,
		MatchCase: req.MatchCase,
		WholeWord: req.WholeWord,
		Regex:     req.Regex,
		SmartCase: r.env.smartCase(),
		Root:      r.root(),
		Include:   req.Include,
		Exclude:   excludes,
	})
}

func (r *textRun) overlay() map[string]editor.Snapshot {
	out := map[string]editor.Snapshot{}
	for _, p := range r.env.openFiles() {
		if buf := r.env.Host.Buffer(p); buf != nil {
			out[p] = buf.Snapshot()
		}
	}
	return out
}

func (r *textRun) start(req textRequest) {
	r.stop()
	if strings.TrimSpace(req.Pattern) == "" {
		r.clear()
		r.changed()
		return
	}
	m, err := r.compile(req)
	if err != nil {
		r.clear()
		r.err, r.pattern = patternMessage(err), req.Pattern
		r.changed()
		return
	}
	limit := req.Limit
	if limit <= 0 {
		limit = resultLimit
	}
	ctx, cancel := context.WithCancel(context.Background())
	r.cancel = cancel
	gen := r.currentGen()
	r.matcher, r.pattern = m, req.Pattern
	r.searching, r.fresh, r.err = true, true, ""
	r.changed()
	opts := textsearch.Options{Root: r.root(), Overlay: textsearch.SnapshotOverlay(r.overlay()), Limit: limit}
	scope := r.scope(req)
	source, ok := r.narrowed(scope, req)
	if !ok {
		source = r.fileSource(m, req)
	}
	r.running, r.found = scope, nil
	applog.Go(func() {
		opts.Files, opts.Rels = source(ctx)
		stats, err := textsearch.Search(ctx, m, opts, func(fr textsearch.FileResult) { r.enqueue(gen, fr) })
		if err != nil && ctx.Err() != nil {
			return
		}
		r.env.Host.Update(func() { r.finish(gen, stats) })
	})
}

func (r *textRun) searchDir(req textRequest) string {
	if req.Directory == "" || filepath.IsAbs(req.Directory) {
		return cmp.Or(req.Directory, r.root())
	}
	return filepath.Join(r.root(), req.Directory)
}

func (r *textRun) narrowed(scope textScope, req textRequest) (func(ctx context.Context) (files, rels []string), bool) {
	prev := r.done
	if prev == nil || prev.scope != scope || req.Regex || req.WholeWord || strings.ContainsAny(req.Pattern, "\r\n") || !strings.Contains(req.Pattern, prev.pattern) {
		return nil, false
	}
	dir := r.searchDir(req)
	files := slices.Clone(prev.paths)
	for _, p := range r.env.openFiles() {
		if fsutil.Within(dir, p) {
			files = append(files, p)
		}
	}
	slices.Sort(files)
	files = slices.Compact(files)
	return func(context.Context) ([]string, []string) { return files, nil }, true
}

func (r *textRun) fileSource(m *textsearch.Matcher, req textRequest) func(ctx context.Context) (files, rels []string) {
	root := r.root()
	dir := r.searchDir(req)
	inDir := func(paths []string) []string {
		return slices.DeleteFunc(paths, func(p string) bool { return !fsutil.Within(dir, p) })
	}
	if !req.NonProject && r.env.useIgnoreFiles() && r.env.Files != nil {
		index := r.env.Files
		return func(ctx context.Context) ([]string, []string) {
			rels, ready := index.Paths()
			if !ready {
				return inDir(walkAbs(ctx, root, m)), nil
			}
			if dir == root {
				return nil, rels
			}
			return inDir(absPaths(root, rels)), nil
		}
	}
	return func(ctx context.Context) ([]string, []string) { return inDir(walkAbs(ctx, root, m)), nil }
}

func walkAbs(ctx context.Context, root string, m *textsearch.Matcher) []string {
	rels, _ := textsearch.WalkFiles(ctx, root, m.SkipDir)
	return absPaths(root, rels)
}

func absPaths(root string, rels []string) []string {
	out := make([]string, len(rels))
	for i, rel := range rels {
		out[i] = filepath.Join(root, filepath.FromSlash(rel))
	}
	return out
}

func (r *textRun) enqueue(gen int, fr textsearch.FileResult) {
	r.mu.Lock()
	if gen != r.gen {
		r.mu.Unlock()
		return
	}
	r.pending = append(r.pending, fr)
	schedule := !r.scheduled
	r.scheduled = true
	r.mu.Unlock()
	if schedule {
		time.AfterFunc(flushInterval, func() { r.env.Host.Update(func() { r.flush(gen) }) })
	}
}

func (r *textRun) takePending(gen int) ([]textsearch.FileResult, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	if gen != r.gen {
		return nil, false
	}
	out := r.pending
	r.pending, r.spare, r.scheduled = r.spare[:0], nil, false
	return out, true
}

func (r *textRun) flush(gen int) {
	batch, ok := r.takePending(gen)
	if !ok || len(batch) == 0 {
		return
	}
	r.replaceIfFresh()
	slices.SortFunc(batch, func(a, b textsearch.FileResult) int { return strings.Compare(a.Path, b.Path) })
	for _, fr := range batch {
		r.files = append(r.files, NewFileNode(fr.Path, relTo(r.root(), fr.Path), fr.Matches))
		r.found = append(r.found, fr.Path)
		r.total += len(fr.Matches)
	}
	r.recycle(batch)
	r.version++
	r.changed()
}

func (r *textRun) recycle(batch []textsearch.FileResult) {
	clear(batch)
	r.mu.Lock()
	r.spare = batch[:0]
	r.mu.Unlock()
}

func (r *textRun) replaceIfFresh() {
	if r.fresh {
		r.files, r.total, r.fresh, r.renewed = nil, 0, false, true
	}
}

func (r *textRun) finish(gen int, stats textsearch.Stats) {
	r.flush(gen)
	if gen != r.currentGen() {
		return
	}
	r.replaceIfFresh()
	r.searching, r.truncated = false, stats.Truncated
	r.done = nil
	if !stats.Truncated {
		r.done = &textFiles{scope: r.running, pattern: r.pattern, paths: r.found}
	}
	r.found = nil
	r.version++
	r.changed()
}
