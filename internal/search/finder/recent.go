package finder

import (
	"strings"

	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/picker"
	"github.com/ZerGo0/editor/internal/fuzzy"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/search/everywhere"
	"github.com/egoist/mygo/ui"
)

const (
	recentLabel       = "Recent Files"
	toolWindowsGroup  = "Views"
	recentPlaceholder = "Type to filter recent files and views"
	recentListLabel   = "Recent files and views"
)

type recentRow struct {
	file everywhere.Result
	tool *ToolWindow
}

type RecentFiles struct {
	env     Env
	open    *ui.Signal[bool]
	query   *ui.Signal[string]
	results *picker.ResultsState
	items   []recentRow
	rows    []picker.Row
	listed  string
}

func NewRecentFiles(env Env) *RecentFiles {
	return &RecentFiles{env: env, open: ui.NewSignal(false), query: ui.NewSignal(""), results: picker.NewResultsState()}
}

func (r *RecentFiles) IsOpen() bool { return r.open.Get() }

func (r *RecentFiles) Open() {
	r.query.Set("")
	r.refresh()
	r.open.Set(true)
}

func (r *RecentFiles) Close() {
	r.open.Set(false)
}

func (r *RecentFiles) refresh() {
	r.listed = r.query.Peek()
	q := strings.TrimSpace(r.listed)
	var files []everywhere.Result
	if r.env.Engine != nil {
		sess := r.env.Engine.Session()
		sess.MarkOpen(r.env.openFiles())
		files = sess.Recent(recentFetchLimit)
	}
	active := r.env.Host.ActivePath()
	var tools []ToolWindow
	if r.env.ToolWindows != nil {
		tools = r.env.ToolWindows()
	}
	r.items, r.rows = nil, nil
	var fileRows []picker.Row
	for _, f := range filterFiles(files, q, active) {
		item := list.Item{Label: f.Label, Matches: f.Positions, Description: f.Detail, Leading: icons.FileLeading(f.Label, false, false)}
		r.items = append(r.items, recentRow{file: f})
		fileRows = append(fileRows, picker.Row{Item: item})
	}
	if len(fileRows) > 0 {
		r.rows = append(r.rows, picker.Row{Kind: picker.RowHeader, Title: recentLabel})
		r.rows = append(r.rows, fileRows...)
		r.items = append([]recentRow{{}}, r.items...)
	}
	rs := fuzzy.Filter(q, len(tools), func(i int) string { return tools[i].Title })
	if len(rs) > 0 {
		r.rows = append(r.rows, picker.Row{Kind: picker.RowHeader, Title: toolWindowsGroup})
		r.items = append(r.items, recentRow{})
	}
	for _, m := range rs {
		t := tools[m.Index]
		r.items = append(r.items, recentRow{tool: &t})
		r.rows = append(r.rows, picker.Row{Item: list.Item{Label: t.Title, Matches: m.Match.Positions, Icon: t.Icon}, Keys: t.Keys})
	}
	r.results.Reset(r.rows)
}

func filterFiles(files []everywhere.Result, q, active string) []everywhere.Result {
	var out []everywhere.Result
	for _, f := range files {
		if f.Path == active {
			continue
		}
		if q != "" {
			m, ok := fuzzy.Find(q, f.Label)
			if !ok {
				continue
			}
			f.Positions = m.Positions
		}
		out = append(out, f)
	}
	return out
}

func (r *RecentFiles) View() {
	ui.Show(r.open.Get, r.mount)
}

func (r *RecentFiles) mount() {
	ui.Watch(r.query.Get, func(q, _ string) {
		if q != r.listed {
			r.refresh()
		}
	})
	picker.Dialog(recentLabel, picker.DialogOptions{WindowKeys: r.env.WindowKeys, OnClose: r.Close}, r.body)
}

func (r *RecentFiles) body() {
	in := picker.Query(recentLabel, r.query, picker.QueryOptions{Placeholder: recentPlaceholder, SelectAll: true, OnKeys: r.keys})
	picker.Results(r.results, picker.ResultsOptions{Label: recentListLabel, Empty: r.empty, Input: func() ui.Element { return in }, OnAccept: r.accept})
}

func (r *RecentFiles) keys(k picker.Keys) {
	switch {
	case k.Down:
		r.results.Move(1)
	case k.Up:
		r.results.Move(-1)
	case k.Submitted:
		r.accept(r.results.Selected.Peek())
	}
}

func (r *RecentFiles) empty() {
	feedback.Empty(feedback.EmptyOptions{Icon: icons.History, Title: "No recent files or views"})
}

func (r *RecentFiles) accept(row int) {
	if row < 0 || row >= len(r.items) {
		return
	}
	it := r.items[row]
	switch {
	case it.tool != nil:
		r.Close()
		it.tool.Show()
	case it.file.Path != "":
		r.Close()
		r.env.open(Location{Path: it.file.Path}, OpenOptions{Focus: true})
	}
}
