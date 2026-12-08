package finder

import (
	"cmp"
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/design/picker"
	"github.com/ZerGo0/editor/internal/findwidget"
	"github.com/egoist/mygo/ui"
)

type Tab int

const (
	TabAll Tab = iota
	TabActions
	TabFiles
	TabText
	tabCount
)

var tabTitles = [tabCount]string{"All", "Actions", "Files", "Text"}

func (t Tab) String() string {
	if t < 0 || t >= tabCount {
		return tabTitles[TabAll]
	}
	return tabTitles[t]
}

func parseTab(name string) Tab {
	for i, n := range tabTitles {
		if strings.EqualFold(n, name) {
			return Tab(i)
		}
	}
	return TabAll
}

const (
	ScopeProject   = "Project"
	ScopeDirectory = "Directory"
)

type State struct {
	Tab          string             `json:"tab,omitempty"`
	Query        string             `json:"query,omitempty"`
	MatchCase    bool               `json:"matchCase,omitempty"`
	WholeWord    bool               `json:"wholeWord,omitempty"`
	Regex        bool               `json:"regex,omitempty"`
	Preview      bool               `json:"preview,omitempty"`
	FileTypes    []string           `json:"fileTypes,omitempty"`
	NonProject   bool               `json:"nonProject,omitempty"`
	With         string             `json:"with,omitempty"`
	PreserveCase bool               `json:"preserveCase,omitempty"`
	ShowReplace  bool               `json:"showReplace,omitempty"`
	Mask         string             `json:"mask,omitempty"`
	Scope        string             `json:"scope,omitempty"`
	Directory    string             `json:"directory,omitempty"`
	Layout       picker.Layout      `json:"layout"`
	History      findwidget.History `json:"history,omitzero"`
}

type options struct {
	query, with, mask, scope, directory                                         *ui.Signal[string]
	matchCase, wholeWord, regex, preview, nonProject, preserveCase, showReplace *ui.Signal[bool]
	fileTypes                                                                   *ui.Signal[[]string]
	layout                                                                      *ui.Signal[picker.Layout]
	history                                                                     findwidget.History
}

func newOptions() options {
	return options{
		query: ui.NewSignal(""), with: ui.NewSignal(""), mask: ui.NewSignal(""), scope: ui.NewSignal(ScopeProject), directory: ui.NewSignal(""),
		matchCase: ui.NewSignal(false), wholeWord: ui.NewSignal(false), regex: ui.NewSignal(false), preview: ui.NewSignal(false),
		nonProject: ui.NewSignal(false), preserveCase: ui.NewSignal(false), showReplace: ui.NewSignal(false),
		fileTypes: ui.NewSignalFunc[[]string](nil, slices.Equal), layout: ui.NewSignal(picker.Layout{}),
	}
}

func (o *options) set(st State) {
	o.query.Set(st.Query)
	o.with.Set(st.With)
	o.mask.Set(st.Mask)
	o.scope.Set(cmp.Or(st.Scope, ScopeProject))
	o.directory.Set(st.Directory)
	o.matchCase.Set(st.MatchCase)
	o.wholeWord.Set(st.WholeWord)
	o.regex.Set(st.Regex)
	o.preview.Set(st.Preview)
	o.nonProject.Set(st.NonProject)
	o.preserveCase.Set(st.PreserveCase)
	o.showReplace.Set(st.ShowReplace)
	o.fileTypes.Set(st.FileTypes)
	o.layout.Set(st.Layout)
	o.history = st.History
}

func (o *options) state() State {
	return State{
		Query: o.query.Peek(), MatchCase: o.matchCase.Peek(), WholeWord: o.wholeWord.Peek(), Regex: o.regex.Peek(), Preview: o.preview.Peek(),
		FileTypes: o.fileTypes.Peek(), NonProject: o.nonProject.Peek(), With: o.with.Peek(), PreserveCase: o.preserveCase.Peek(),
		ShowReplace: o.showReplace.Peek(), Mask: o.mask.Peek(), Scope: o.scope.Peek(), Directory: o.directory.Peek(),
		Layout: o.layout.Peek(), History: o.history,
	}
}
