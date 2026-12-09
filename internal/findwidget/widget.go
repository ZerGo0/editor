package findwidget

import (
	"errors"
	"regexp/syntax"
	"unicode/utf8"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	findLabel          = "Find"
	replaceLabel       = "Replace"
	toggleReplaceLabel = "Toggle Replace"
	noResults          = "No results"
	invalidRegexp      = "Invalid regular expression"
	numericFeatures    = "tnum"
	resizeLabel        = "Resize Find"
)

var (
	matchCase = field.Toggle{Icon: icons.CaseSensitive, Label: "Match Case", Keys: "⌥⌘C"}
	wholeWord = field.Toggle{Icon: icons.WholeWord, Label: "Match Whole Word", Keys: "⌥⌘W"}
	useRegexp = field.Toggle{Icon: icons.Regex, Label: "Use Regular Expression", Keys: "⌥⌘R"}
	keepCase  = field.Toggle{Icon: icons.PreserveCase, Label: "Preserve Case", Keys: "⌥⌘P"}

	toggleKeys = map[string]ui.Key{
		matchCase.Label: ui.KeyC, wholeWord.Label: ui.KeyW, useRegexp.Label: ui.KeyR, keepCase.Label: ui.KeyP, FindInSelection.Label: ui.KeyL,
	}
)

var (
	barShape      = s.Of(s.MinWidth(0), s.Padding(token.PadPopover.Px()), s.BorderWidth(token.BorderWidth.Px()), s.Radius(token.RadiusPopover.Px()))
	contentShape  = s.Of(s.Direction(s.Horizontal), s.Align(s.Stretch), s.Gap(token.GapTight.Px()), s.MinWidth(0))
	rowsShape     = s.Of(s.Gap(token.GapInline.Px()), s.Shrink(1), s.MinWidth(0))
	fieldRowShape = s.Of(s.Align(s.Start), s.Gap(token.GapInline.Px()))
	inputShape    = s.Of(s.Shrink(1), s.MinWidth(0))
	controlsShape = s.Of(s.Height(token.ControlHeight.Px()), s.Align(s.Center), s.Gap(token.GapTight.Px()), s.NoShrink(true))
	statusShape   = s.Of(token.TextLabel.Attr(), s.SingleLine(true), s.FontFeatures(numericFeatures), s.MinWidth(token.FindStatusWidth.Px()))
	sashPlace     = s.Of(s.Left(0), s.Top(0), s.Bottom(0))
)

var ToggleMods = ui.Alt | ui.Cmd

func ToggleKey(label string) ui.Key { return toggleKeys[label] }

func Toggles(caseOn, wordOn, regexOn *ui.Signal[bool]) []field.Toggle {
	toggles := []field.Toggle{matchCase, wholeWord, useRegexp}
	for i, on := range []*ui.Signal[bool]{caseOn, wordOn, regexOn} {
		toggles[i].On = on
	}
	return toggles
}

func PreserveCase(on *ui.Signal[bool]) field.Toggle {
	t := keepCase
	t.On = on
	return t
}

func Render(bar ui.Element, f *editor.FindBar) { build(bar, f, nil, nil) }

func ForEditor(st *editor.State, sh *Shared) func(bar ui.Element, f *editor.FindBar) {
	return func(bar ui.Element, f *editor.FindBar) { build(bar, f, st, sh) }
}

type found struct {
	count   int
	problem string
}

func build(bar ui.Element, f *editor.FindBar, st *editor.State, sh *Shared) {
	p := token.Of()
	sh.apply(f)
	bar.Role(ui.RoleToolbar).Style(barShape, s.Background(p.Layer.Widget), s.BorderColor(p.Border.Widget), s.TextColor(p.Text.Primary),
		token.ElevationPopover.Attr(p))
	result := ui.NewMemo(func() found {
		f.Query().Get()
		f.Status().Get()
		f.Invalid().Get()
		count, _ := f.Matches()
		return found{count: count, problem: regexpError(f.Err())}
	})
	none := func() bool { return result.Get().count == 0 }
	var input ui.Element
	content := ui.Row().Style(contentShape)
	toggleShortcuts(content, f, sh)
	stepShortcuts(content, f, sh)
	content.Children(func() {
		replacing := f.Replacing()
		action.ExpandButton(toggleReplaceLabel, replacing.Get, action.IconOptions{Disabled: func() bool { return !f.CanReplace() }, KeepFocus: true}).
			OnClick(func() { replacing.Set(!replacing.Peek()) })
		ui.Column().Style(rowsShape).Children(func() {
			input = findRow(p, f, st, sh, result)
			ui.Show(replacing, func() { replaceRow(f, sh, none) })
		})
	})
	if sh != nil {
		pane.Sash(pane.SashOptions{Label: resizeLabel, OnResize: sh.resizer(input)}).Style(sashPlace)
	}
}

func toggleShortcuts(el ui.Element, f *editor.FindBar, sh *Shared) {
	toggles := append(Toggles(options(f, sh)), field.Toggle{Label: FindInSelection.Label, On: f.InSelection()})
	for _, t := range toggles {
		on := t.On
		el.OnShortcut(ToggleMods, ToggleKey(t.Label), func() { on.Set(!on.Peek()) })
	}
}

func findRow(p *token.Palette, f *editor.FindBar, st *editor.State, sh *Shared, result *ui.Memo[found]) ui.Element {
	none := func() bool { return result.Get().count == 0 }
	remember := func() { sh.remember(f.Query().Peek()) }
	return fieldRow(sh, func() {
		in := Field(findLabel, f.Query(), FieldOptions{Error: func() string { return result.Get().problem }, Toggles: Toggles(options(f, sh)),
			History: sh.history(), AutoFocus: true, OnSubmit: func(submit Submit) {
				remember()
				switch submit {
				case Enter:
					f.Next()
				case ShiftEnter:
					f.Previous()
				case AltEnter:
					f.SelectAll()
				}
			}})
		in.SetTextSelection(0, utf8.RuneCountInString(f.Query().Peek()))
		in.OnKey(func(k ui.KeyEvent) bool {
			if sh == nil || k.Key != ui.KeyEscape || k.Mods != 0 {
				return false
			}
			remember()
			f.Close()
			return true
		})
		if st != nil {
			in.OnFocus(func(on bool) {
				if on {
					seedInSelection(st, f)
				}
			})
		}
	}, func() {
		status(p, f, result)
		PreviousMatch.Render(none).OnClick(func() {
			remember()
			f.Previous()
		})
		NextMatch.Render(none).OnClick(func() {
			remember()
			f.Next()
		})
		FindInSelection.Toggle(f.InSelection())
		Close.Render(nil).OnClick(func() {
			remember()
			f.Close()
		})
	})
}

func replaceRow(f *editor.FindBar, sh *Shared, none func() bool) {
	remembering := func(do func()) func() {
		return func() {
			sh.rememberReplacement(f.Replacement().Peek())
			do()
		}
	}
	replaceOne, replaceAll := remembering(f.Replace), remembering(f.ReplaceAll)
	fieldRow(sh, func() {
		Field(replaceLabel, f.Replacement(), FieldOptions{History: sh.replaceHistory(), OnSubmit: func(submit Submit) {
			switch submit {
			case Enter:
				replaceOne()
			case CmdEnter:
				replaceAll()
			}
		}})
	}, func() {
		ReplaceOne.Render(none).OnClick(replaceOne)
		ReplaceAll.Render(none).OnClick(replaceAll)
	})
}

func fieldRow(sh *Shared, input, controls func()) ui.Element {
	var col ui.Element
	ui.Row().Style(fieldRowShape).Children(func() {
		col = ui.Column().Style(inputShape, s.Width(sh.inputWidth)).Children(input)
		ui.Row().Style(controlsShape).Children(controls)
	})
	return col
}

func status(p *token.Palette, f *editor.FindBar, result *ui.Memo[found]) {
	empty := func() bool { return f.Query().Get() == "" }
	text := func() string {
		if empty() || result.Get().count == 0 {
			return noResults
		}
		return f.Status().Get()
	}
	color := func() s.Color {
		switch {
		case empty():
			return p.Text.Secondary
		case result.Get().count == 0:
			return p.Tone(token.ToneError)
		}
		return p.Text.Primary
	}
	ui.Text(text).Style(statusShape, s.TextColor(color)).Role(ui.RoleStatus)
}

func regexpError(err error) string {
	if err == nil {
		return ""
	}
	var se *syntax.Error
	if errors.As(err, &se) {
		return invalidRegexp + ": " + se.Code.String()
	}
	return invalidRegexp
}

func seedInSelection(st *editor.State, f *editor.FindBar) {
	if f.Query().Peek() != "" || f.InSelection().Peek() {
		return
	}
	for _, sel := range st.Selections() {
		if st.Buffer.Pos(sel.Anchor).Line != st.Buffer.Pos(sel.Head).Line {
			f.InSelection().Set(true)
			return
		}
	}
}
