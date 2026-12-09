package prefs

import (
	"reflect"
	"slices"
	"strings"

	"github.com/ZerGo0/editor/internal/command"
	"github.com/ZerGo0/editor/internal/design"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/dialog"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/desktop"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/ZerGo0/editor/internal/jsonc"
	"github.com/ZerGo0/editor/internal/keymap"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	maxStrokes      = 2
	sourceUser      = "User"
	sourceDefault   = "Default"
	keysLabel       = "Keyboard Shortcuts"
	keysSearchLabel = "Search keyboard shortcuts"
	keysJSONOpen    = "Open Keyboard Shortcuts (JSON)"
	recordHint      = "Press Enter to save, or Escape to cancel."
	waitingKeys     = "Waiting for keys..."
	copyCommandID   = "Copy Command ID"
	recordKeysLabel = "Record Keys"
	recordKeysID    = "keybindings.editor.recordSearchKeys"
	rowActionSlots  = 3
	noRow           = -1
)

var actionsWidth = rowActionSlots*token.IconButtonSize.Px() + (rowActionSlots-1)*token.GapTight.Px()

var (
	headerShape = s.Of(s.Height(token.HeaderHeight.Px()), s.Width(s.Fill), s.NoShrink(true), s.Padding(0, token.PadRow.Px()), s.Gap(token.GapControl.Px()),
		s.Align(s.Center), underline)
	keyCellShape     = s.Of(s.Width(token.KeyColumnWidth.Px()), s.NoShrink(true), s.Align(s.Center), s.Overflow(s.Clip))
	whenCellShape    = s.Of(s.Width(token.WhenColumnWidth.Px()), s.NoShrink(true), s.Align(s.Center), s.Overflow(s.Clip))
	sourceCellShape  = s.Of(s.Width(token.SourceColumnWidth.Px()), s.NoShrink(true), s.Align(s.Center))
	actionsCellShape = s.Of(s.Width(actionsWidth), s.NoShrink(true), s.Justify(s.End), s.Align(s.Center))
	actionsShape     = s.Of(s.Gap(token.GapTight.Px()), s.Align(s.Center), s.Invisible(true), s.GroupHover(s.Invisible(false)))
	keyRowShape      = s.Of(s.Grow(1), s.MinWidth(0), s.Height(s.Fill), s.Gap(token.GapControl.Px()), s.Align(s.Center))
	commandShape     = s.Of(token.TextBody.Attr(), s.SingleLine(true), s.Grow(1), s.Shrink(1), s.MinWidth(0))
	clipShape        = s.Of(s.SingleLine(true), shrinkShape)
	captureShape     = s.Of(s.Height(token.ControlHeight.Px()), s.Width(s.Fill), s.Align(s.Center), s.Justify(s.Center), s.Radius(token.RadiusControl.Px()),
		s.BorderWidth(token.BorderWidth.Px()))
)

type KeysView struct {
	Keys       *keymap.Store
	Commands   *command.Registry
	OpenJSON   func()
	rev        *ui.Signal[int]
	query      *ui.Signal[string]
	list       *ui.ListElement[keyRow, int]
	row        *ui.Signal[int]
	rec        recorder
	err        *ui.Signal[string]
	width      viewWidth
	search     searchFocus
	recordKeys *ui.Signal[bool]
	recording  bool
	recorded   keymap.Chord
}

type keyColumns struct{ when, source bool }

type keyRow struct {
	index   int
	cmd     *command.Command
	binding *keymap.Binding
	custom  bool
}

type recorder struct {
	open    *ui.Signal[bool]
	command string
	old     *keymap.Binding
	chord   *ui.Signal[keymap.Chord]
}

func NewKeysView(keys *keymap.Store, commands *command.Registry, openJSON func()) *KeysView {
	return &KeysView{
		Keys:       keys,
		Commands:   commands,
		OpenJSON:   openJSON,
		rev:        ui.NewSignal(0),
		query:      ui.NewSignal(""),
		row:        ui.NewSignal(noRow),
		rec:        recorder{open: ui.NewSignal(false), chord: ui.NewSignalFunc[keymap.Chord](nil, slices.Equal)},
		err:        ui.NewSignal(""),
		search:     newSearchFocus(),
		recordKeys: ui.NewSignal(false),
	}
}

func (v *KeysView) Refresh() {
	v.rev.Set(v.rev.Peek() + 1)
}

func (v *KeysView) current() *keymap.Keymap {
	v.rev.Get()
	return v.Keys.Current
}

func (v *KeysView) rows(f keyFilter) []keyRow {
	km := v.current()
	var out []keyRow
	add := func(r keyRow) {
		r.index, r.custom = len(out), v.customized(r.cmd.ID)
		out = append(out, r)
	}
	for _, cmd := range v.Commands.All() {
		var bound []keymap.Binding
		for _, b := range km.Bindings() {
			if b.Command == cmd.ID {
				if owner, _ := km.Lookup(b.Chord); owner.Command == cmd.ID {
					bound = append(bound, b)
				}
			}
		}
		text := cmd.Label() + " " + cmd.ID
		if len(bound) == 0 {
			if f.match(text, false, false) {
				add(keyRow{cmd: cmd})
			}
			continue
		}
		for i := range bound {
			b := bound[i]
			if f.match(text+" "+b.Chord.Label()+" "+b.Chord.String(), true, b.User) {
				add(keyRow{cmd: cmd, binding: &b})
			}
		}
	}
	return out
}

func sameRows(a, b []keyRow) bool {
	return reflect.DeepEqual(a, b)
}

func (v *KeysView) columns() keyColumns {
	w := v.width.get()
	if w <= 0 {
		return keyColumns{when: true, source: true}
	}
	gap := token.GapControl.Px()
	fixed := 2*token.PadRow.Px() + token.KeyColumnWidth.Px() + actionsWidth + 2*gap + token.KeysCommandMinWidth.Px()
	room := w - fixed
	source := token.SourceColumnWidth.Px() + gap
	when := token.WhenColumnWidth.Px() + gap
	return keyColumns{source: room >= source, when: room >= source+when}
}

func (v *KeysView) View() {
	root := ui.Column().Style(viewShape)
	v.width = viewWidth(list.ObserveWidth(root))
	cols := ui.NewMemo(v.columns)
	rows := ui.NewMemoFunc(func() []keyRow { return v.rows(parseKeyFilter(v.query.Get())) }, sameRows)
	ui.Watch(func() int { return len(rows.Get()) }, func(n, _ int) {
		if v.row.Peek() >= n {
			v.row.Set(n - 1)
		}
	})
	ui.Watch(v.recordKeys.Get, func(on, _ bool) {
		if on != v.recording {
			v.startRecording(on)
		}
	})
	ui.Watch(v.query.Get, func(q, _ string) {
		if q == "" && v.recording && len(v.recorded) > 0 {
			v.startRecording(false)
		}
	})
	root.Children(func() {
		toolbar(keysLabel, func() {
			ui.Box().Style(growShape).Children(func() {
				ui.DynamicOn(func() string { return v.current().Label(recordKeysID) }, func(recordKeys string) { v.searchInput(recordKeys, rows) })
			})
			openJSONButton(keysJSONOpen, v.width, v.OpenJSON)
		})
		problems(func() []jsonc.Problem { return v.current().Errors }, v.err.Get)
		v.header(cols.Get)
		o := list.ViewOptions[keyRow, int]{Label: keysLabel, Select: v.row, Empty: v.empty}
		v.list = list.View(rows, func(r keyRow) int { return r.index }, o, func(r keyRow) list.Item { return v.item(r, cols.Get) }).OnActivate(v.record)
	})
	v.recorderView()
}

func (v *KeysView) searchInput(recordKeys string, rows *ui.Memo[[]keyRow]) {
	in := field.SearchInput(keysSearchLabel, v.query, field.SearchOptions{Placeholder: "Search by command, ID or key, @source:user", ID: "keys-search",
		Toggles: []field.Toggle{{Icon: icons.Dot, Label: recordKeysLabel, Keys: recordKeys, On: v.recordKeys}}})
	v.search.bind(in)
	in.OnKey(func(k ui.KeyEvent) bool {
		if k.Key != ui.KeyDown || k.Mods != 0 || len(rows.Peek()) == 0 {
			return false
		}
		v.row.Set(max(v.row.Peek(), 0))
		v.list.Focus()
		return true
	})
	in.OnKey(v.recordSearchKey)
}

func (v *KeysView) empty() {
	feedback.Empty(feedback.EmptyOptions{Icon: icons.Search, Title: "No keyboard shortcuts found", Message: "No command matches the search.",
		Action: "Clear Search", OnAction: func() { v.query.Set("") }})
}

func (v *KeysView) Focus() {
	v.search.want.Set(true)
}

func (v *KeysView) SearchFocused() bool {
	return v.search.focused()
}

func (v *KeysView) ToggleRecordKeys() {
	v.startRecording(!v.recordKeys.Peek())
	v.search.want.Set(true)
}

func (v *KeysView) startRecording(on bool) {
	v.recording, v.recorded = on, nil
	if on {
		v.query.Set("")
	}
	v.recordKeys.Set(on)
}

func keyInput(k ui.KeyEvent) ui.InputEvent {
	return ui.InputEvent{Kind: ui.InputKeyDown, Key: k.Key, Physical: k.Physical, Code: k.Code, Mods: k.Mods, Repeat: k.Repeat}
}

func (v *KeysView) recordSearchKey(k ui.KeyEvent) bool {
	if !v.recordKeys.Peek() {
		return false
	}
	stroke := keymap.StrokeFor(keyInput(k))
	if stroke.Key == ui.KeyUnknown && !stroke.ByCode() {
		return false
	}
	if stroke.Mods == 0 && stroke.Key == ui.KeyEscape || (keymap.Chord{stroke}).Label() == v.current().Label(recordKeysID) {
		v.startRecording(false)
		return true
	}
	if len(v.recorded) == maxStrokes {
		v.recorded = nil
	}
	v.recorded = append(v.recorded, stroke)
	v.query.Set(v.recorded.String())
	return true
}

func (v *KeysView) header(cols func() keyColumns) {
	p := token.Of()
	ui.Row().Style(headerShape, s.BorderColor(p.Border.Section)).Children(func() {
		design.Text("Command", token.TextCaption).Style(growShape)
		columns(cols, func() { design.Text("Keybinding", token.TextCaption) }, func() { design.Text("When", token.TextCaption) },
			func() { design.Text("Source", token.TextCaption) }, nil)
	})
}

func columns(cols func() keyColumns, keys, when, source, actions func()) {
	ui.Row().Style(keyCellShape).Children(keys)
	ui.Show(func() bool { return cols().when }, func() { ui.Row().Style(whenCellShape).Children(when) })
	ui.Show(func() bool { return cols().source }, func() { ui.Row().Style(sourceCellShape).Children(source) })
	cell := ui.Row().Style(actionsCellShape)
	if actions != nil {
		cell.Children(actions)
	}
}

func (r keyRow) texts() (keys, when, source string) {
	if r.binding == nil {
		return "", "", ""
	}
	keys, source = r.binding.Chord.Label(), sourceDefault
	if r.binding.User {
		source = sourceUser
	}
	if r.binding.When != nil {
		when = r.binding.When.String()
	}
	return keys, when, source
}

func (v *KeysView) item(r keyRow, cols func() keyColumns) list.Item {
	label := r.cmd.Label()
	return list.Item{
		Tooltip: r.cmd.ID,
		Menu:    func(m *ui.Menu) { v.menu(m, r) },
		Content: func() {
			p := token.Of()
			keys, when, source := r.texts()
			selected := func() bool { return v.row.Get() == r.index }
			row := ui.Row().Style(keyRowShape).Label(label).
				Description(strings.Join(slices.DeleteFunc([]string{r.cmd.ID, keys, when, source}, func(s string) bool { return s == "" }), ", "))
			row.Children(func() {
				ui.Spans([]ui.Span{{Text: label + "  ", Style: s.TextColor(p.Text.Primary)}, {Text: r.cmd.ID, Style: s.TextColor(p.Text.Secondary)}}).
					Style(commandShape).AccessHidden(true)
				columns(cols, func() {
					if keys != "" {
						badge.Keys(keys)
					}
				}, func() {
					design.Text(when, token.TextMono).Style(clipShape).AccessHidden(true)
				}, func() {
					design.Text(source, token.TextCaption).Style(s.SingleLine(true)).AccessHidden(true)
				}, func() {
					ui.Row().Style(actionsShape, s.When(selected, s.Invisible(false))).Children(func() { v.actions(r) })
				})
			})
		},
	}
}

func (v *KeysView) actions(r keyRow) {
	label := r.cmd.Label()
	if r.binding == nil {
		action.IconButton(icons.Plus, "Add keybinding of "+label, action.IconOptions{Tooltip: "Add Keybinding", ID: "add"}).OnClick(func() { v.record(r) })
	} else {
		action.IconButton(icons.Edit, "Change keybinding of "+label, action.IconOptions{Tooltip: "Change Keybinding", ID: "change"}).OnClick(func() { v.record(r) })
		action.IconButton(icons.Minus, "Remove keybinding of "+label, action.IconOptions{Tooltip: "Remove Keybinding", ID: "remove"}).
			OnClick(func() { v.remove(r.cmd.ID, r.binding) })
	}
	if r.custom {
		action.IconButton(icons.Undo, "Reset keybindings of "+label, action.IconOptions{Tooltip: "Reset Keybinding", ID: "reset"}).OnClick(func() { v.reset(r.cmd.ID) })
	}
}

func (v *KeysView) menu(m *ui.Menu, r keyRow) {
	change := "Add Keybinding..."
	if r.binding != nil {
		change = "Change Keybinding..."
	}
	m.Item(change).OnClick(func() { v.record(r) })
	if r.binding != nil {
		m.Item("Remove Keybinding").OnClick(func() { v.remove(r.cmd.ID, r.binding) })
	}
	m.Item("Reset Keybinding").Disabled(!v.customized(r.cmd.ID)).OnClick(func() { v.reset(r.cmd.ID) })
	m.Separator()
	m.Item(copyCommandID).OnClick(func() { desktop.WriteText(r.cmd.ID) })
}

func (v *KeysView) record(r keyRow) {
	v.rec.command, v.rec.old = r.cmd.ID, r.binding
	v.rec.chord.Set(nil)
	v.rec.open.Set(true)
}

func (v *KeysView) customized(id string) bool {
	return slices.ContainsFunc(v.Keys.User, func(e keymap.Entry) bool {
		return e.Command == id || e.Command == "-"+id
	})
}

func (v *KeysView) write(entries []keymap.Entry) {
	msg := ""
	if err := v.Keys.SetUser(entries); err != nil {
		msg = err.Error()
	}
	v.err.Set(msg)
	v.Refresh()
}

func (v *KeysView) withoutUserBinding(id string, b *keymap.Binding) []keymap.Entry {
	return slices.DeleteFunc(slices.Clone(v.Keys.User), func(e keymap.Entry) bool {
		chord, err := keymap.ParseChord(e.Key)
		return e.Command == id && err == nil && chord.Equal(b.Chord)
	})
}

func (v *KeysView) remove(id string, b *keymap.Binding) {
	if b.User {
		v.write(v.withoutUserBinding(id, b))
		return
	}
	v.write(append(slices.Clone(v.Keys.User), keymap.Entry{Key: b.Chord.String(), Command: "-" + id}))
}

func (v *KeysView) reset(id string) {
	v.write(slices.DeleteFunc(slices.Clone(v.Keys.User), func(e keymap.Entry) bool {
		return e.Command == id || e.Command == "-"+id
	}))
}

func (v *KeysView) assign(id string, old *keymap.Binding, chord keymap.Chord) {
	entries := slices.Clone(v.Keys.User)
	switch {
	case old != nil && old.User:
		entries = v.withoutUserBinding(id, old)
	case old != nil:
		entries = append(entries, keymap.Entry{Key: old.Chord.String(), Command: "-" + id})
	}
	v.write(append(entries, keymap.Entry{Key: chord.String(), Command: id}))
}

func (v *KeysView) recorderView() {
	r := &v.rec
	ui.Show(r.open, func() {
		title := "Press the keys for " + v.title(r.command)
		dialog.Modal(r.open, title, dialog.Options{Hint: recordHint}, func() {
			p := token.Of()
			box := ui.Row().Key("capture").Style(captureShape, s.Background(p.Layer.Input), s.BorderColor(p.Accent.Focus)).Focusable().AutoFocus().Label(title)
			box.OnKey(v.capture)
			box.Children(func() {
				ui.DynamicOn(func() string { return r.chord.Get().Label() }, func(keys string) {
					if keys == "" {
						design.Text(waitingKeys, token.TextCaption)
						return
					}
					badge.Keys(keys)
				})
			})
			ui.DynamicOn(v.conflict, func(owner string) {
				if owner == "" {
					return
				}
				design.Inline(token.GapRowIcon, func() {
					ui.Icon(feedback.ToneIcon(token.ToneWarning)).Style(iconShape, s.TextColor(p.Severity.Warning))
					design.Text("Already used by "+v.title(owner)+".", token.TextBody)
				})
			})
		})
	})
}

func (v *KeysView) conflict() string {
	r := &v.rec
	chord := r.chord.Get()
	if len(chord) == 0 {
		return ""
	}
	if b, ok := v.current().Lookup(chord); ok && b.Command != r.command {
		return b.Command
	}
	return ""
}

func (v *KeysView) title(id string) string {
	if cmd := v.Commands.Get(id); cmd != nil {
		return cmd.Label()
	}
	return id
}

func (v *KeysView) capture(k ui.KeyEvent) bool {
	r := &v.rec
	stroke := keymap.StrokeFor(keyInput(k))
	if stroke.Key == ui.KeyUnknown && !stroke.ByCode() {
		return false
	}
	chord := r.chord.Peek()
	switch {
	case stroke.Mods == 0 && stroke.Key == ui.KeyEscape:
		r.open.Set(false)
	case stroke.Mods == 0 && stroke.Key == ui.KeyEnter && len(chord) > 0:
		r.open.Set(false)
		v.assign(r.command, r.old, chord)
	default:
		if len(chord) == maxStrokes {
			chord = nil
		}
		r.chord.Set(append(slices.Clone(chord), stroke))
	}
	return true
}
