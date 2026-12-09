package design

import (
	"errors"

	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/field"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	galleryLoadingRows  = 4
	galleryLoadingWords = 3
	galleryTaskValue    = 0.45
	galleryNameError    = "A file or folder name cannot end with a slash."
)

var galleryPair = style.Of(style.Width(style.Fill), style.Gap(token.GapGroup.Px()))

var galleryHalf = style.Of(style.Grow(1), style.Basis(0))

func galleryAlways() bool { return true }

func galleryButtons(g *gallery) {
	gallerySection("Buttons", func() {
		Inline(token.GapControl, func() {
			action.Button("Commit", action.ButtonOptions{Variant: action.Primary, Icon: icons.Check, Keys: "⌘↩"})
			action.Button("Discard", action.ButtonOptions{})
			action.Button("Cancel", action.ButtonOptions{Variant: action.Ghost})
			action.Button("Disabled", action.ButtonOptions{Variant: action.Primary, Disabled: galleryAlways})
			action.Button("Small", action.ButtonOptions{Small: true})
		})
		Inline(token.GapControl, func() {
			action.SplitButton("Commit", action.SplitOptions{Variant: action.Primary, Menu: func(m *ui.Menu) {
				action.Item(m, "Commit & Push", action.ItemOptions{})
				action.Item(m, "Commit & Sync", action.ItemOptions{})
			}})
			action.IconButton(icons.Refresh, "Refresh", action.IconOptions{Keys: "⌘R"})
			action.IconButton(icons.ListView, "View as List", action.IconOptions{Active: galleryAlways})
			action.IconButton(icons.Push, "Push", action.IconOptions{Disabled: galleryAlways})
			action.MenuIconButton(icons.More, "More Actions...", action.IconOptions{}, func(m *ui.Menu) {
				action.Item(m, "Pull", action.ItemOptions{})
			})
			action.ToggleIconButton(icons.CaseSensitive, "Match Case", g.matchCase, action.IconOptions{Keys: "⌥⌘C"})
			action.ToggleIconButton(icons.WholeWord, "Match Whole Word", g.wholeWord, action.IconOptions{Keys: "⌥⌘W"})
			action.ExpandButton("Toggle Replace", g.expanded.Get, action.IconOptions{}).OnClick(func() { g.expanded.Set(!g.expanded.Peek()) })
		})
	})
}

func galleryInputs(g *gallery) {
	gallerySection("Inputs", func() {
		field.TextInput("Message", g.textValue, field.InputOptions{Placeholder: "Message (⌘↩ to commit)"})
		field.TextInput("File name", g.invalid, field.InputOptions{Error: func() string { return galleryNameError }})
		field.SearchInput("Search", g.query, field.SearchOptions{Placeholder: "Search", Toggles: []field.Toggle{
			{Icon: icons.CaseSensitive, Label: "Match Case", Keys: "⌥⌘C", On: g.matchCase},
			{Icon: icons.Regex, Label: "Use Regular Expression", Keys: "⌥⌘R", On: g.wholeWord},
		}})
		field.TextArea("Description", g.notes, field.AreaOptions{MinLines: 2})
		Inline(token.GapSection, func() {
			action.Select("Color Theme", g.choice, []action.Option[string]{{Value: "dark", Label: "Dark Modern"}, {Value: "light", Label: "Light Modern"}}, action.SelectOptions{})
			action.SelectButton("Branch", "All Branches", action.SelectOptions{})
			action.Checkbox("Auto Save", g.checked, action.ChoiceOptions{})
			action.Checkbox("Word Wrap", g.unchecked, action.ChoiceOptions{})
			action.Checkbox("Locked", g.checked, action.ChoiceOptions{Disabled: galleryAlways, ID: "locked"})
		})
		Inline(token.GapSection, func() {
			action.Switch("Minimap", g.on, action.ChoiceOptions{})
			action.Switch("Sticky Scroll", g.off, action.ChoiceOptions{})
		})
	})
}

var galleryFiles = []list.Item{
	{Label: "gallery.go", Icon: icons.File, Git: token.GitModified, Description: "internal/design"},
	{Label: "palette.go", Icon: icons.File, Matches: []int{0, 1, 2}, Git: token.GitAdded, Count: 2},
	{Label: "tokens.md", Icon: icons.File, Git: token.GitUntracked},
	{Label: "old.go", Icon: icons.File, Git: token.GitDeleted, Strike: true},
	{Label: "vendor", Icon: icons.Folder, Git: token.GitIgnored, Muted: true},
}

var galleryTree = map[string][]string{
	"":                {"internal", "go.mod"},
	"internal":        {"internal/design", "internal/icons"},
	"internal/design": {"internal/design/token", "internal/design/list"},
}

func galleryLists(g *gallery) {
	gallerySection("Lists and trees", func() {
		ui.Row().Style(galleryPair).Children(func() {
			galleryHalfRows(len(galleryFiles), func() {
				list.View(rowIndexes(len(galleryFiles)), rowKey, list.ViewOptions[int, int]{Label: "Changes", Select: g.listRow}, func(i int) list.Item {
					it := galleryFiles[i]
					it.Actions = func() {
						action.IconButton(icons.Undo, "Discard Changes", action.IconOptions{})
						action.IconButton(icons.Plus, "Stage Changes", action.IconOptions{})
					}
					return it
				})
			})
			galleryHalfRows(len(galleryFiles), func() {
				list.Tree(galleryTree[""], func(k string) string { return k }, func(k string) []string { return galleryTree[k] },
					list.ViewOptions[string, string]{Label: "Files", Select: g.treeRow, Expanded: g.treeOpen},
					func(k string) list.Item {
						icon := icons.File
						if galleryTree[k] != nil {
							icon = icons.Folder
						}
						return list.Item{Label: baseName(k), Icon: icon}
					})
			})
		})
	})
}

func galleryHalfRows(n int, body func()) {
	ui.Column().Style(galleryHalf, style.Height(token.RowHeight.Px()*float32(n))).Children(body)
}

func baseName(path string) string {
	for i := len(path) - 1; i >= 0; i-- {
		if path[i] == '/' {
			return path[i+1:]
		}
	}
	return path
}

func galleryBadges() {
	gallerySection("Badges and labels", func() {
		Inline(token.GapControl, func() {
			badge.Count(3, badge.CountOptions{})
			badge.Count(1200, badge.CountOptions{Accent: true})
			badge.Tag("draft", badge.TagOptions{})
			badge.Tag("bug", badge.TagOptions{Tone: token.ToneError})
			badge.Tag("ready", badge.TagOptions{Tone: token.ToneSuccess, Icon: icons.Check})
			badge.Avatar("Ada Lovelace", token.AvatarSize)
			badge.Avatar("Grace Hopper", token.AvatarSize)
			badge.Keys("⌘K ⌘S")
		})
		Inline(token.GapInline, func() {
			for s := token.GitAdded; s <= token.GitSubmodule; s++ {
				badge.Decoration(s)
			}
		})
		Inline(token.GapInline, func() {
			font := ui.Font{Family: token.FontMono, Size: token.TextMono.Px()}
			for _, m := range []struct {
				text string
				tone token.Tone
			}{{"[U+202E]", token.ToneError}, {"с", token.ToneWarning}, {"", token.ToneWarning}} {
				sample := m.text
				if sample == "" {
					sample = " "
				}
				box := ui.Row().Style(style.Width(badge.CodeMarkWidth(sample, font)), style.Height(token.TextMono.LineHeight())).Label("Code mark " + sample)
				badge.CodeMark(box, m.text, badge.CodeMarkOptions{Font: font, Tone: m.tone})
			}
		})
	})
}

func galleryFeedback() {
	gallerySection("Feedback", func() {
		feedback.ProgressBar("Loading")
		feedback.Task("Fetch: Receiving objects 45%", feedback.TaskOptions{Value: func() float64 { return galleryTaskValue }, Cancel: "Cancel Fetch", OnCancel: func() {}})
		Inline(token.GapControl, func() {
			feedback.Spinner("Loading")
			Text("Body text", token.TextBody)
			Text("Label text", token.TextLabel)
			Text("Caption text", token.TextCaption)
			Text("const x = 1", token.TextMono)
		})
		for _, t := range []token.Tone{token.ToneInfo, token.ToneWarning, token.ToneError} {
			feedback.Notice(feedback.NoticeOptions{Tone: t, Text: "Git is not installed. Install it to use Source Control.", Action: "Learn More", OnAction: func() {}, OnDismiss: func() {}})
		}
		ui.Row().Style(galleryPair).Children(func() {
			feedback.Empty(feedback.EmptyOptions{Icon: icons.GitBranch, Title: "No source control providers", Message: "Open a folder that contains a Git repository.", Action: "Open Folder", OnAction: func() {}}).Style(galleryHalf)
			feedback.Error("Could not load pull requests", errors.New("network is unreachable"), func() {}).Style(galleryHalf)
		})
		list.Skeleton("Loading pull requests...", galleryLoadingRows, func(i int) list.Item {
			return list.Item{Label: feedback.Placeholder(i, galleryLoadingWords), Icon: icons.PullRequest, Description: feedback.Placeholder(i+1, 1)}
		})
	})
}
