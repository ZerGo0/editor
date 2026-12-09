package design

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/badge"
	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/design/feedback"
	"github.com/ZerGo0/editor/internal/design/filediff"
	"github.com/ZerGo0/editor/internal/design/list"
	"github.com/ZerGo0/editor/internal/design/picker"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const galleryPickerRowCount = 5

var galleryScopes = []string{"All", "Files", "Symbols", "Text", "Actions"}

var galleryPickerTabs = []picker.Tab{{Title: "All"}, {Title: "Actions"}, {Title: "Files"}, {Title: "Text"}}

type featureState struct {
	scope, layout, row, pickerTab *ui.Signal[int]
	pickerRows                    *picker.ResultsState
	fileOpen, fileViewed          *ui.Signal[bool]
}

func newFeatureState() featureState {
	rows := picker.NewResultsState()
	rows.Clamp(galleryPickerRows)
	return featureState{scope: ui.NewSignal(0), layout: ui.NewSignal(0), row: ui.NewSignal(0), pickerTab: ui.NewSignal(0),
		pickerRows: rows, fileOpen: ui.NewSignal(true), fileViewed: ui.NewSignal(false)}
}

var galleryFlatRows = []list.Item{
	{Label: "Waiting for My Review", Strong: true, Branch: true, Open: true, Count: 2},
	{Label: "Fix the layout", Depth: 1, Description: "#12 · 3h ago", Leading: galleryPRIcon, Trailing: galleryPRTrailing},
	{Label: "Add caching", Depth: 1, Description: "#31 · 1d ago", Leading: galleryPRIcon, Trailing: galleryPRTrailing},
	{Label: "internal/design", Strong: true, Branch: true, Open: true, Count: 3},
	{Depth: 1, Rich: galleryMatch, Description: "gallery.go:42"},
}

var (
	galleryScopeRow = style.Of(style.Width(style.Fill), style.Gap(token.GapInline.Px()), style.Wrap(true))
	galleryIconSize = style.Of(style.Width(token.IconSize.Px()), style.Height(token.IconSize.Px()), style.NoShrink(true))
	gallerySmallIco = style.Of(style.Width(token.IconSizeSmall.Px()), style.Height(token.IconSizeSmall.Px()), style.NoShrink(true))
)

func galleryFeatures(g *gallery) {
	f := &g.features
	gallerySection("Scope chips and flat trees", func() {
		ui.Row().Style(galleryScopeRow).Role(ui.RoleTabList).Label("Search scope").Children(func() {
			for i, name := range galleryScopes {
				count := ""
				if name == "Text" {
					count = "12"
				}
				action.Chip(name, action.ChipOptions{Active: func() bool { return f.scope.Get() == i }, Count: count, ID: "gallery-scope-" + name}).
					OnClick(func() { f.scope.Set(i) })
			}
		})
		galleryRows(len(galleryFlatRows), func() {
			list.View(rowIndexes(len(galleryFlatRows)), rowKey, list.ViewOptions[int, int]{Label: "Results", Tree: true, Select: f.row},
				func(i int) list.Item { return galleryFlatRows[i] })
		})
	})
	gallerySection("Detail page parts", func() {
		Inline(token.GapControl, func() {
			action.Segmented("Diff layout", f.layout, []string{"Split", "Unified"}, action.SegmentedOptions{})
			badge.Tag("bug", badge.TagOptions{Hex: "d73a4a"})
			badge.Tag("docs", badge.TagOptions{Hex: "0075ca"})
			badge.Tag("Merged", badge.TagOptions{Tone: token.ToneInfo})
		})
		detail.Card("Checks", detail.CardOptions{Count: 2}, func() {
			detail.Property("Labels", func() { badge.Tag("bug", badge.TagOptions{Hex: "d73a4a"}) }, func() {
				action.Button("Edit Labels", action.ButtonOptions{Small: true})
			})
			detail.Comment(detail.CommentOptions{Author: "Ada Lovelace", Verb: "commented", Time: "1h ago"}, func() { Text("Looks good to me.", token.TextBody) })
			detail.Activity("Grace Hopper", "closed this pull request", "2h ago")
		})
		feedback.Empty(feedback.EmptyOptions{Icon: icons.Github, Title: "Sign in to GitHub", Message: "Run this command in a terminal, then check again:",
			Code: "gh auth login", Action: "Check Again", OnAction: func() {}, Link: "Copy Command", OnLink: func() {}})
	})
	gallerySection("File diff header", func() {
		for _, h := range galleryFileHeaders {
			o := h
			o.Open = f.fileOpen.Get
			o.OnToggle = func() { f.fileOpen.Set(!f.fileOpen.Peek()) }
			o.Viewed, o.OnViewed = f.fileViewed.Get, f.fileViewed.Set
			o.Actions = func() {
				action.IconButton(icons.Plus, "Stage Changes", action.IconOptions{})
				action.IconButton(icons.File, "Open File", action.IconOptions{})
			}
			filediff.Header(o)
		}
	})
	gallerySection("Search popup parts", func() {
		picker.Tabs("Search scope", f.pickerTab, galleryPickerTabs)
		picker.Results(f.pickerRows, picker.ResultsOptions{Label: "Gallery results", Rows: galleryPickerRowCount})
	})
}

func galleryRows(n int, body func()) {
	ui.Column().Style(style.Width(style.Fill), style.Height(token.RowHeight.Px()*float32(n))).Children(body)
}

func rowIndexes(n int) []int {
	rows := make([]int, n)
	for i := range rows {
		rows[i] = i
	}
	return rows
}

func rowKey(i int) int { return i }

var galleryFileHeaders = []filediff.HeaderOptions{
	{Path: "internal/design/filediff/header.go", Status: token.GitModified, Adds: 24, Dels: 6},
	{Path: "internal/design/new.go", OldPath: "internal/design/old.go", Status: token.GitRenamed, Adds: filediff.CountHidden, Dels: filediff.CountHidden},
}

var galleryPickerRows = []picker.Row{
	{Kind: picker.RowHeader, Title: "Files"},
	{Item: list.Item{Label: "gallery.go", Description: "internal/design", Icon: icons.File, Matches: []int{0, 1}}},
	{Kind: picker.RowMore, Title: "More files (4)"},
	{Kind: picker.RowHeader, Title: "Actions"},
	{Item: list.Item{Label: "Go Back", Icon: icons.ArrowLeft}, Keys: "⌃-"},
}

func galleryPRIcon() {
	ui.Icon(icons.PullRequest).Style(galleryIconSize, style.TextColor(token.Of().Tone(token.ToneSuccess)))
}

func galleryPRTrailing() {
	badge.Tag("draft", badge.TagOptions{})
	ui.Icon(icons.Check).Style(gallerySmallIco, style.TextColor(token.Of().Tone(token.ToneSuccess)))
	badge.Avatar("Ada Lovelace", token.AvatarSize)
}

func galleryMatch(s list.Style) []ui.Span {
	return []ui.Span{{Text: "func ", Style: style.TextColor(s.Text)}, {Text: "Gallery", Style: style.Of(style.TextColor(s.Text), style.FontWeight(style.Weight(token.WeightBold)))}, {Text: "(c *ui.Context)", Style: style.TextColor(s.Text)}}
}
