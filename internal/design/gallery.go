package design

import (
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/icons"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	galleryBack    = "workbench.action.navigateBack"
	galleryForward = "workbench.action.navigateForward"
	galleryOpen    = "workbench.action.quickOpen"
	galleryRefresh = "workbench.action.refresh"
	galleryTreeRow = "internal/design/list"
	galleryListRow = 1
	galleryCount   = 2
)

type gallery struct {
	checked, unchecked, on, off      *ui.Signal[bool]
	matchCase, wholeWord, expanded   *ui.Signal[bool]
	textValue, invalid, query, notes *ui.Signal[string]
	choice                           *ui.Signal[string]
	tab, activity                    *ui.Signal[int]
	listRow                          *ui.Signal[int]
	treeRow                          *ui.Signal[string]
	treeOpen                         *ui.Set[string]
	sectionOpen, sectionClosed       *ui.Signal[bool]
	features                         featureState
}

func newGallery() *gallery {
	return &gallery{
		checked: ui.NewSignal(true), unchecked: ui.NewSignal(false), on: ui.NewSignal(true), off: ui.NewSignal(false),
		matchCase: ui.NewSignal(true), wholeWord: ui.NewSignal(false), expanded: ui.NewSignal(false),
		textValue: ui.NewSignal("Fix layout"), invalid: ui.NewSignal("main.go/"), query: ui.NewSignal("design"),
		notes:  ui.NewSignal("Adds the design system.\nTokens and components."),
		choice: ui.NewSignal("dark"), tab: ui.NewSignal(0), activity: ui.NewSignal(0),
		listRow: ui.NewSignal(galleryListRow), treeRow: ui.NewSignal(galleryTreeRow), treeOpen: ui.NewSet("internal", "internal/design"),
		sectionOpen: ui.NewSignal(true), sectionClosed: ui.NewSignal(false),
		features: newFeatureState(),
	}
}

var (
	galleryFill      = s.Of(s.Width(s.Fill), s.Height(s.Fill), s.Gap(0))
	galleryThemeCol  = s.Of(s.Grow(1), s.Basis(0), s.Height(s.Fill), s.MinWidth(0))
	galleryBodyShape = s.Of(s.Width(s.Fill), s.Padding(token.PadPanel.Px()), s.Gap(token.GapSection.Px()))
	galleryTitleBar  = s.Of(s.Width(s.Fill), s.Height(token.TitleBarHeight.Px()), s.Padding(0, token.PadRow.Px()), s.Gap(token.GapTight.Px()),
		s.Align(s.Center), s.BorderWidth(0, 0, token.BorderWidth.Px(), 0))
	galleryStatusBar = s.Of(s.Width(s.Fill), s.Height(token.StatusBarHeight.Px()), s.Align(s.Center), s.BorderWidth(token.BorderWidth.Px(), 0, 0, 0))
)

var galleryActivities = []chrome.Activity{
	{Icon: icons.Explorer, Label: "Explorer", Keys: "⇧⌘E"},
	{Icon: icons.Search, Label: "Search", Keys: "⇧⌘F"},
	{Icon: icons.GitBranch, Label: "Source Control", Keys: "⌃⇧G", Badge: 3},
	{Icon: icons.PullRequest, Label: "Pull Requests"},
}

var galleryTabs = []chrome.Tab{
	{Label: "gallery.go", Icon: icons.File, Git: token.GitModified},
	{Label: "tokens.md", Icon: icons.File, Dirty: true},
	{Label: "Preview", Icon: icons.Preview, Preview: true},
	{Label: "main.go", Icon: icons.File, Pinned: true},
}

func Gallery() ui.Element {
	return ui.Row().Key("design-gallery").Style(galleryFill).Children(func() {
		for _, p := range []*token.Palette{token.Dark(), token.Light()} {
			name := "light"
			if p.Dark {
				name = "dark"
			}
			g := newGallery()
			ui.Themed(p.Theme()).Key(name).Style(galleryThemeCol, s.Background(p.Layer.SideBar)).Children(func() { galleryColumn(g) })
		}
	})
}

var gallerySections = []func(g *gallery){
	galleryButtons,
	galleryInputs,
	galleryLists,
	func(_ *gallery) { galleryBadges() },
	func(_ *gallery) { galleryFeedback() },
	galleryFeatures,
}

func galleryColumn(g *gallery) {
	ui.Column().Style(galleryFill).Children(func() {
		galleryChrome(g)
		galleryBody(g, gallerySections)
	})
}

func galleryBody(g *gallery, sections []func(g *gallery)) {
	ui.Column().Style(galleryBodyShape).Children(func() {
		for _, section := range sections {
			section(g)
		}
	})
}

func gallerySection(title string, body func()) {
	Stack(token.GapStack, func() {
		Text(title, token.TextTitle)
		body()
	})
}

func galleryChrome(g *gallery) {
	p := token.Of()
	ui.Row().Style(galleryTitleBar, s.Background(p.Layer.TitleBar), s.BorderColor(p.Border.Default)).Children(func() {
		chrome.NavButton(icons.ArrowLeft, galleryBack, galleryHistory)
		chrome.NavButton(icons.ArrowRight, galleryForward, galleryHistory)
		Spacer()
		chrome.CommandCenter("editor", galleryOpen, nil)
		Spacer()
		action.IconButton(icons.SidebarRight, "Toggle Secondary Side Bar", action.IconOptions{Keys: "⌥⌘B"})
	})
	ui.Column().Style(s.Width(s.Fill), s.Background(p.Layer.SideBar)).Children(func() {
		chrome.ActivityBar("Views", g.activity, func() []chrome.Activity { return galleryActivities }, nil)
		pane.ViewTitle("Explorer", pane.TitleOptions{ShowActions: true, Actions: func() {
			action.IconButton(icons.FileAdd, "New File", action.IconOptions{})
			action.IconButton(icons.FolderAdd, "New Folder", action.IconOptions{})
			action.CommandIconButton(icons.Refresh, galleryRefresh)
			action.IconButton(icons.CollapseAll, "Collapse Folders in Explorer", action.IconOptions{})
		}})
		pane.Header("Open Editors", g.sectionOpen, pane.SectionOptions{Count: func() int { return galleryCount }})
		pane.Header("Outline", g.sectionClosed, pane.SectionOptions{Border: true, Busy: func() bool { return true }})
	})
	chrome.TabStrip(g.tab, func() []chrome.Tab { return galleryTabs }, chrome.TabStripOptions{Label: "Editors", Actions: func() {
		action.IconButton(icons.Split, "Split Editor Right", action.IconOptions{Keys: "⌘\\"})
		action.IconButton(icons.More, "More Actions...", action.IconOptions{})
	}})
	ui.Column().Style(s.Width(s.Fill), s.Background(p.Layer.Editor)).Children(func() {
		chrome.Breadcrumbs("Breadcrumbs", []chrome.Crumb{{Label: "internal"}, {Label: "design"}, {Label: "gallery.go", Icon: icons.File}})
	})
	ui.Row().Style(galleryStatusBar, s.Background(p.Layer.StatusBar), s.BorderColor(p.Border.Default)).Children(func() {
		chrome.StatusItem("main", chrome.StatusOptions{Icon: icons.GitBranch, Tooltip: "Checkout Branch"})
		chrome.StatusItem("2", chrome.StatusOptions{Icon: icons.Error, Tooltip: "Problems"})
		chrome.StatusItem("1", chrome.StatusOptions{Icon: icons.Warning, Tone: token.ToneWarning, Tooltip: "Warnings"})
		Spacer()
		chrome.StatusItem("Ln 12, Col 4", chrome.StatusOptions{Tooltip: "Go to Line/Column"})
		chrome.StatusItem("UTF-8", chrome.StatusOptions{Tooltip: "Select Encoding"})
		chrome.StatusItem("Go", chrome.StatusOptions{Tooltip: "Select Language Mode"})
	})
}

func galleryHistory(m *ui.Menu) {
	action.Item(m, "gallery.go", action.ItemOptions{Icon: icons.File})
	action.Item(m, "tokens.md", action.ItemOptions{Icon: icons.File})
}
