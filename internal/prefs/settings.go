package prefs

import (
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"path/filepath"
	"slices"
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/desktop"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/jsonc"
	"github.com/ZerGo0/editor/internal/settings"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	listSeparator    = ","
	editInJSONLabel  = "Edit in settings.json"
	scopeUser        = 0
	scopeFolder      = 1
	overriddenLabel  = "Also modified in Folder"
	searchLabel      = "Search settings"
	settingsLabel    = "Settings"
	categoriesLabel  = "Setting Categories"
	modifiedOnly     = "Show Modified Settings Only"
	resetLabel       = "Reset"
	resetSetting     = "Reset Setting"
	copySettingID    = "Copy Setting ID"
	copySettingJSON  = "Copy Setting as JSON"
	settingsJSONOpen = "Open Settings (JSON)"
	brokenSuffix     = " has errors. Fix the file to change settings here."
	wholeNumberHint  = "Enter a whole number."
	numberHint       = "Enter a number."
	rangeHint        = "Enter a value from %v to %v."
	numberListHint   = "Enter whole numbers separated by commas."
)

var (
	stripShape   = s.Of(s.Width(s.Fill), s.NoShrink(true), s.Padding(token.GapStack.Px(), token.PadView.Px()))
	bodyShape    = s.Of(s.Grow(1), s.Width(s.Fill), s.MinHeight(0))
	listShape    = s.Of(s.Grow(1), s.Height(s.Fill), s.MinWidth(0), s.Padding(token.GapStack.Px(), token.PadView.Px()))
	navShape     = s.Of(s.Width(token.SettingsNavWidth.Px()), s.NoShrink(true), s.Height(s.Fill), s.Padding(token.GapStack.Px(), 0), s.BorderWidth(0, token.BorderWidth.Px(), 0, 0))
	controlShape = s.Of(s.Width(token.SettingsControl.Px()), s.NoShrink(true))
)

type SettingsView struct {
	Store          *settings.Store
	Folder         *settings.Store
	OpenJSON       func()
	OpenFolderJSON func()
	rev            *ui.Signal[int]
	scope          *ui.Signal[int]
	query          *ui.Signal[string]
	modified       *ui.Signal[bool]
	category       *ui.Signal[int]
	matchSel       *ui.Signal[int]
	drafts         *ui.Signal[map[string]string]
	err            *ui.Signal[string]
	list           *ui.ListElement[*settings.Def, string]
	width          viewWidth
	search         searchFocus
}

func NewSettingsView(store, folder *settings.Store, openJSON, openFolderJSON func()) *SettingsView {
	return &SettingsView{
		Store:          store,
		Folder:         folder,
		OpenJSON:       openJSON,
		OpenFolderJSON: openFolderJSON,
		rev:            ui.NewSignal(0),
		scope:          ui.NewSignal(scopeUser),
		query:          ui.NewSignal(""),
		modified:       ui.NewSignal(false),
		category:       ui.NewSignal(0),
		matchSel:       ui.NewSignal(0),
		drafts:         ui.NewSignalFunc[map[string]string](nil, maps.Equal),
		err:            ui.NewSignal(""),
		search:         newSearchFocus(),
	}
}

func (v *SettingsView) Refresh() {
	v.rev.Set(v.rev.Peek() + 1)
}

func (v *SettingsView) ShowFolder() {
	v.scope.Set(scopeFolder)
	v.drafts.Set(nil)
}

func (v *SettingsView) Focus() {
	v.search.want.Set(true)
}

func (v *SettingsView) store() *settings.Store {
	v.rev.Get()
	if v.scope.Get() == scopeFolder && v.Folder != nil {
		return v.Folder
	}
	return v.Store
}

func (v *SettingsView) openJSON() {
	open := v.OpenJSON
	if v.scope.Peek() == scopeFolder && v.OpenFolderJSON != nil {
		open = v.OpenFolderJSON
	}
	if open != nil {
		open()
	}
}

func (v *SettingsView) filter() settingFilter {
	f := parseSettingFilter(v.query.Get())
	f.modified = f.modified || v.modified.Get()
	return f
}

func (v *SettingsView) setDraft(key, text string) {
	drafts := maps.Clone(v.drafts.Peek())
	if drafts == nil {
		drafts = map[string]string{}
	}
	drafts[key] = text
	v.drafts.Set(drafts)
}

func (v *SettingsView) dropDraft(key string) {
	if _, ok := v.drafts.Peek()[key]; !ok {
		return
	}
	drafts := maps.Clone(v.drafts.Peek())
	delete(drafts, key)
	v.drafts.Set(drafts)
}

func (v *SettingsView) clearDrafts() {
	v.drafts.Set(nil)
	v.err.Set("")
}

func (v *SettingsView) View() {
	ui.OnCleanup(v.clearDrafts)
	root := ui.Column().Style(viewShape)
	v.width = viewWidth(list.ObserveWidth(root))
	defs := ui.NewMemoFunc(func() []*settings.Def { return v.visible(v.filter()) }, slices.Equal[[]*settings.Def])
	active := func() bool { return v.filter().active() }
	root.Children(func() {
		toolbar(settingsLabel, func() {
			if v.Folder != nil {
				action.Segmented("Settings scope", v.scope, []string{"User", "Folder"}, action.SegmentedOptions{}).OnChange(v.clearDrafts)
			}
			ui.Box().Style(growShape).Children(func() {
				v.search.bind(field.SearchInput(searchLabel, v.query, field.SearchOptions{
					Placeholder: "Search settings by name or ID, @modified, @id:",
					Toggles:     []field.Toggle{{Icon: icons.Filter, Label: modifiedOnly, On: v.modified}},
					ID:          "settings-search",
				}))
			})
			openJSONButton(settingsJSONOpen, v.width, v.openJSON)
		})
		ui.Show(func() bool { return v.store().Broken }, v.brokenBanner, func() {
			problems(func() []jsonc.Problem { return v.store().Errors }, v.err.Get)
		})
		ui.Show(func() bool { return v.width.narrow() && !active() }, v.categoryPicker)
		ui.Row().Style(bodyShape).Children(func() {
			ui.Show(func() bool { return !v.width.narrow() }, func() { v.categories(defs) })
			v.list = ui.List(defs, func(d *settings.Def) string { return d.Key }, func(d *settings.Def, _ ui.ListRow) { v.row(d) }).
				Style(listShape).Label(settingsLabel)
			v.list.Children(func() { ui.DynamicOn(active, v.empty) })
		})
	})
}

func (v *SettingsView) brokenBanner() {
	ui.Box().Style(stripShape).Children(func() {
		ui.DynamicOn(func() string { return filepath.Base(v.store().Path) }, func(name string) {
			feedback.Notice(feedback.NoticeOptions{Tone: token.ToneWarning, Text: name + brokenSuffix, Action: settingsJSONOpen, OnAction: v.openJSON})
		})
	})
}

func (v *SettingsView) categoryPicker() {
	opts := make([]action.Option[int], len(settings.Categories))
	for i, name := range settings.Categories {
		opts[i] = action.Option[int]{Value: i, Label: name}
	}
	ui.Row().Style(stripShape).Children(func() {
		action.Select(categoriesLabel, v.category, opts, action.SelectOptions{ID: "category-picker"}).OnChange(func() {
			v.list.ScrollTo(0, s.Start)
		})
	})
}

func (v *SettingsView) empty(active bool) {
	o := feedback.EmptyOptions{Icon: icons.Search, Title: "No settings found", Message: "No setting matches the search."}
	if active {
		o.Action, o.OnAction = "Clear Search", func() {
			v.query.Set("")
			v.modified.Set(false)
		}
	}
	feedback.Empty(o)
}

func (v *SettingsView) visible(f settingFilter) []*settings.Def {
	var out []*settings.Def
	st := v.store()
	folder := v.scope.Get() == scopeFolder
	category := settings.Categories[min(max(v.category.Get(), 0), len(settings.Categories)-1)]
	for i := range settings.Defs {
		d := &settings.Defs[i]
		if folder && d.AppWide {
			continue
		}
		if !f.active() && d.Category != category {
			continue
		}
		if f.match(d, st.IsSet(d.Key)) {
			out = append(out, d)
		}
	}
	return out
}

type categoryEntry struct {
	index int
	name  string
	first int
	count int
}

func (v *SettingsView) navEntries(f settingFilter, defs []*settings.Def) []categoryEntry {
	if !f.active() {
		out := make([]categoryEntry, len(settings.Categories))
		for i, name := range settings.Categories {
			out[i] = categoryEntry{index: i, name: name}
		}
		return out
	}
	var out []categoryEntry
	for i, d := range defs {
		if j := slices.IndexFunc(out, func(e categoryEntry) bool { return e.name == d.Category }); j >= 0 {
			out[j].count++
			continue
		}
		out = append(out, categoryEntry{index: len(out), name: d.Category, first: i, count: 1})
	}
	return out
}

func (v *SettingsView) categories(defs *ui.Memo[[]*settings.Def]) {
	p := token.Of()
	entries := ui.NewMemoFunc(func() []categoryEntry { return v.navEntries(v.filter(), defs.Get()) }, slices.Equal[[]categoryEntry])
	ui.Watch(func() int { return len(entries.Get()) }, func(n, _ int) {
		if last := max(n-1, 0); v.matchSel.Peek() > last {
			v.matchSel.Set(last)
		}
	})
	ui.Column().Style(navShape, s.BorderColor(p.Border.Section)).Children(func() {
		ui.DynamicOn(func() bool { return v.filter().active() }, func(active bool) {
			sel := v.category
			if active {
				sel = v.matchSel
			}
			o := list.ViewOptions[categoryEntry, int]{Label: categoriesLabel, Select: sel}
			list.View(entries, func(e categoryEntry) int { return e.index }, o, func(e categoryEntry) list.Item {
				label := e.name
				if active {
					label = fmt.Sprintf("%s (%d)", e.name, e.count)
				}
				return list.Item{Label: label, OnClick: func() { v.list.ScrollTo(e.first, s.Start) }, Rich: func(st list.Style) []ui.Span {
					if st.Text == p.Text.Primary {
						st.Text = p.Text.Strong
					}
					return list.Spans(label, nil, st.Text, st.Highlight)
				}}
			})
		})
	})
}

func (v *SettingsView) overridden(d *settings.Def) bool {
	v.rev.Get()
	return v.scope.Get() == scopeUser && v.Folder != nil && v.Folder.IsSet(d.Key)
}

func (v *SettingsView) row(d *settings.Def) {
	ui.DynamicOn(func() bool { return v.overridden(d) }, func(overridden bool) {
		modified := func() bool { return v.store().IsSet(d.Key) }
		o := design.SettingOptions{Category: d.Category, Modified: modified, Menu: func(m *ui.Menu) { v.menu(m, d, modified()) }}
		if overridden {
			o.Note = overriddenLabel
		}
		design.SettingRow(d.Title, d.Description, o, func() {
			design.Inline(token.GapControl, func() {
				v.control(d)
				ui.Show(modified, func() {
					action.Button(resetLabel, action.ButtonOptions{Variant: action.Ghost, Small: true, Icon: icons.Undo, ID: "reset"}).
						Label(resetLabel + " " + d.Title).OnClick(func() { v.reset(d) })
				})
			})
		})
	})
}

func (v *SettingsView) menu(m *ui.Menu, d *settings.Def, modified bool) {
	m.Item(resetSetting).Disabled(!modified).OnClick(func() { v.reset(d) })
	m.Separator()
	m.Item(copySettingID).OnClick(func() { desktop.WriteText(d.Key) })
	m.Item(copySettingJSON).OnClick(func() { v.copyJSON(d) })
	m.Separator()
	m.Item(editInJSONLabel).OnClick(v.openJSON)
}

func (v *SettingsView) copyJSON(d *settings.Def) {
	data, err := json.Marshal(v.store().Value(d.Key))
	if err != nil {
		v.err.Set(err.Error())
		return
	}
	desktop.WriteText(strconv.Quote(d.Key) + ": " + string(data))
}

func (v *SettingsView) reset(d *settings.Def) {
	v.apply(v.store().Reset(d.Key))
	v.dropDraft(d.Key)
}

func (v *SettingsView) control(d *settings.Def) {
	off := func() bool { return v.store().Broken }
	switch d.Kind {
	case settings.Bool:
		on := follow(func() bool { return v.store().Bool(d.Key) })
		action.Switch("", on, action.ChoiceOptions{ID: "control", Disabled: off}).Label(d.Title).Description(d.Description).
			OnChange(func() { v.apply(v.store().Set(d.Key, on.Peek())) })
	case settings.Enum:
		sel := follow(func() string { return v.store().String(d.Key) })
		opts := make([]action.Option[string], len(d.Options))
		for i, o := range d.Options {
			opts[i] = action.Option[string]{Value: o, Label: d.OptionLabel(o)}
		}
		action.Select(d.Title, sel, opts, action.SelectOptions{ID: "control", Width: token.SettingsControl, Disabled: off}).Description(d.Description).
			OnChange(func() { v.apply(v.store().Set(d.Key, sel.Peek())) })
	case settings.JSON:
		action.Button(editInJSONLabel, action.ButtonOptions{ID: "control"}).Label(editInJSONLabel + ": " + d.Title).Description(d.Description).OnClick(v.openJSON)
	default:
		v.textControl(d, off)
	}
}

func (v *SettingsView) textControl(d *settings.Def, off func() bool) {
	draft := func() (string, bool) {
		text, ok := v.drafts.Get()[d.Key]
		return text, ok
	}
	text := follow(func() string {
		if t, ok := draft(); ok {
			return t
		}
		return format(v.store().Value(d.Key))
	})
	problem := func() string {
		t, ok := draft()
		if !ok {
			return ""
		}
		if _, err := parse(d, t); err != nil {
			return err.Error()
		}
		return ""
	}
	commit := func() {
		t := text.Peek()
		value, err := parse(d, t)
		if err != nil {
			v.setDraft(d.Key, t)
			return
		}
		v.dropDraft(d.Key)
		if format(v.store().Value(d.Key)) != t {
			v.apply(v.store().Set(d.Key, value))
		}
	}
	ui.Box().Style(controlShape).Children(func() {
		in := field.TextInput(d.Title, text, field.InputOptions{ID: "control", Error: problem, Disabled: off})
		in.Placeholder(func() string { return v.placeholder(d) })
		in.OnChange(func() { v.setDraft(d.Key, text.Peek()) }).OnSubmit(commit)
		ui.Watch(in.Focused, func(on, was bool) {
			switch {
			case on && !was:
				v.setDraft(d.Key, text.Peek())
			case was && !on:
				commit()
			}
		})
		in.OnShortcut(0, ui.KeyEscape, func() { v.dropDraft(d.Key) }).Description(d.Description)
	})
}

func (v *SettingsView) apply(err error) {
	msg := ""
	if err != nil {
		msg = err.Error()
	}
	v.err.Set(msg)
	v.Refresh()
}

func (v *SettingsView) placeholder(d *settings.Def) string {
	if st := v.store(); st.IsSet(d.Key) {
		return format(st.Value(d.Key))
	}
	return defaultHint(d)
}

func defaultHint(d *settings.Def) string {
	if d.Key == settings.FontFamily {
		return token.FontEditor
	}
	return format(d.Default)
}

func format(value any) string {
	switch x := value.(type) {
	case []int:
		parts := make([]string, len(x))
		for i, n := range x {
			parts[i] = strconv.Itoa(n)
		}
		return strings.Join(parts, listSeparator+" ")
	case []string:
		return strings.Join(x, listSeparator+" ")
	case string:
		return x
	}
	return fmt.Sprint(value)
}

func parse(d *settings.Def, text string) (any, error) {
	switch d.Kind {
	case settings.Int:
		n, err := strconv.Atoi(strings.TrimSpace(text))
		if err != nil {
			return nil, errors.New(wholeNumberHint)
		}
		return n, inRange(d, float64(n))
	case settings.Number:
		n, err := strconv.ParseFloat(strings.TrimSpace(text), 64)
		if err != nil {
			return nil, errors.New(numberHint)
		}
		return n, inRange(d, n)
	}
	var parts []string
	for _, p := range strings.Split(text, listSeparator) {
		if p = strings.TrimSpace(p); p != "" {
			parts = append(parts, p)
		}
	}
	switch d.Kind {
	case settings.IntList:
		out := make([]int, 0, len(parts))
		for _, p := range parts {
			n, err := strconv.Atoi(p)
			if err != nil {
				return nil, errors.New(numberListHint)
			}
			out = append(out, n)
		}
		return out, nil
	case settings.StringList:
		if parts == nil {
			parts = []string{}
		}
		return parts, nil
	}
	return text, nil
}

func inRange(d *settings.Def, n float64) error {
	if d.Min == 0 && d.Max == 0 || n >= d.Min && n <= d.Max {
		return nil
	}
	return fmt.Errorf(rangeHint, d.Min, d.Max)
}
