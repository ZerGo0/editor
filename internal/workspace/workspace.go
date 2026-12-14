package workspace

import (
	"context"
	"path/filepath"
	"slices"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/pane"
	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/ZerGo0/editor/internal/gitui"
	"github.com/ZerGo0/editor/internal/glob"
	"github.com/ZerGo0/editor/internal/history"
	"github.com/ZerGo0/editor/internal/issueui"
	"github.com/ZerGo0/editor/internal/layout"
	"github.com/ZerGo0/editor/internal/palette"
	"github.com/ZerGo0/editor/internal/prefs"
	"github.com/ZerGo0/editor/internal/prui"
	"github.com/ZerGo0/editor/internal/reviewui"
	"github.com/ZerGo0/editor/internal/session"
	"github.com/ZerGo0/editor/internal/settings"
	"github.com/ZerGo0/editor/internal/telemetry"
	"github.com/ZerGo0/editor/internal/workspace/filetree"
	"github.com/ZerGo0/editor/internal/workspace/notices"
	"github.com/egoist/mygo"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const defaultSidebarWidth = 260

var TitleBarHeight = int(token.TitleBarHeight.Px())

type Workspace struct {
	codeTheme      *editor.Theme
	wrapOverrides  map[string]bool
	compareSource  string
	mountTab       string
	viewState      ViewState
	OnViewState    func(ViewState)
	OnPanicLoop    func()
	failedBuilds   int
	panicShown     bool
	frames         telemetry.FrameClock
	Root           string
	Name           string
	win            *mygo.Window
	updates        updateQueue
	env            *Env
	docs           map[string]*docEntry
	layout         *layout.Node
	active         *layout.Group
	tree           *filetree.Tree
	rev            *ui.Signal[int]
	config         *ui.Signal[int]
	windowActive   ui.Reader[bool]
	activity       *ui.Memo[activityState]
	sidebarWidth   *ui.Signal[float32]
	sidebarHidden  *ui.Signal[bool]
	font           fontChoice
	nextID         int
	focusTab       *ui.Signal[*layout.Tab]
	lastFocused    *layout.Tab
	focusedTab     *layout.Tab
	edited         bool
	ctx            context.Context
	cancel         context.CancelFunc
	search         searchState
	tools          toolState
	virtual        map[string]*virtualTab
	commitMessages map[string]func()
	insights       insightState
	reviews        map[string]*reviewui.Tab
	history        *history.UI
	palette        *palette.Palette
	goTo           *goToLine
	prompt         prompt
	keys           keyState
	notes          notices.Store
	noteCenter     *ui.Signal[bool]
	noteRev        *ui.Signal[int]
	editorEls      map[*layout.Tab]ui.Element
	cursors        map[*layout.Tab]cursorMemo
	maxGroup       *layout.Group
	hidden         *hiddenParts
	crumbs         crumbFocus
	nav            navState
	focus          focusFlags
	title          titleState
	gutter         *gutterDrag
	closed         []string
	closedViews    []session.Tab
	views          *session.Memento
	pendingViews   map[string]string
	restorers      map[string]viewRestorer
	stateTouched   bool
	sashes         sashStates
	groupsExpanded bool
	OnStateChange  func()
	settingsView   *prefs.SettingsView
	keysView       *prefs.KeysView
	ignored        ignoredState
	statusLeft     []func()
	statusHidden   *ui.Signal[map[string]bool]
	indents        map[string]indentOverride
	symbols        map[string]*symbolEntry
	analysisTimer  *time.Timer
	git            *gitui.Git
	prs            *prui.PRs
	issues         *issueui.Issues
	issueSettings  issueui.Settings
	githubPanes    pane.StackState
	explorerPanes  pane.StackState
	viewers        viewerState
	settings       *settings.Store
	folderStamp    fileStamp
	hot            hotExitState
	outside        map[string]context.CancelFunc
	ec             editorConfigState
	brackets       map[*editor.State]*bracketScan
	unicode        unicodeState
	peek           peekState
	toasts         toastState
}

func New(root string, saved session.Project, env *Env) *Workspace {
	w := &Workspace{
		Root:          root,
		Name:          filepath.Base(root),
		env:           env,
		docs:          map[string]*docEntry{},
		indents:       map[string]indentOverride{},
		symbols:       map[string]*symbolEntry{},
		viewers:       newViewerState(),
		pendingViews:  map[string]string{},
		restorers:     map[string]viewRestorer{},
		rev:           ui.NewSignal(0),
		config:        ui.NewSignal(0),
		sidebarWidth:  ui.NewSignal[float32](defaultSidebarWidth),
		sidebarHidden: ui.NewSignal(saved.SidebarHidden),
		focusTab:      ui.NewSignal[*layout.Tab](nil),
		noteCenter:    ui.NewSignal(false),
		keys:          keyState{pending: newPendingChord()},
		prompt:        newPrompt(),
		toasts:        toastState{focus: ui.NewSignal(false), doNotDisturb: ui.NewSignal(false)},
		noteRev:       ui.NewSignal(0),
		focus:         focusFlags{sideIn: ui.NewSignal(false), want: ui.NewSignal(partNone)},
		crumbs:        crumbFocus{focus: ui.NewSignal(false), menu: ui.NewSignal(false)},
		editorEls:     map[*layout.Tab]ui.Element{},
		palette:       palette.New(),
		githubPanes:   pane.NewStackState(),
		explorerPanes: pane.NewStackState(),
	}
	w.activity = ui.NewMemo(w.activityVersion)
	w.views = session.NewMemento(saved.Views)
	w.closedViews = slices.Clone(saved.ClosedTabs)
	w.settings = settings.LoadFolder(w.folderSettingsPath(), env.Settings)
	w.folderStamp = stampOrZero(w.folderSettingsPath())
	if saved.SidebarWidth > 0 {
		w.sidebarWidth.Set(saved.SidebarWidth)
	}
	expanded := make([]string, 0, len(saved.Expanded))
	for _, p := range saved.Expanded {
		expanded = append(expanded, w.abs(p))
	}
	w.tree = filetree.New(root, expanded)
	w.tree.Hidden = w.excluded
	w.tree.ScrollToRow(saved.TreeTop)
	w.settingsView = prefs.NewSettingsView(env.Settings, w.settings, w.OpenSettingsJSON, w.OpenFolderSettingsJSON)
	w.keysView = prefs.NewKeysView(env.Keys, env.Commands, w.OpenKeybindingsJSON)
	w.trackPrefsState()
	w.trackPaneSizes()
	w.initVirtual()
	w.initEditorConfig()
	w.initBrackets()
	w.ctx, w.cancel = context.WithCancel(context.Background())
	w.initTools(saved)
	w.initInsights()
	w.initSearch(saved)
	w.initPeek()
	w.initGit()
	w.initGitHub()
	w.layout = w.restoreNode(saved.Layout)
	w.loadRecentFiles(saved.RecentFiles)
	if l := saved.LastEdit; l != nil {
		w.nav.lastEdit = &session.Location{Path: w.abs(l.Path), Line: l.Line, Col: l.Col}
	}
	groups := w.layout.Groups()
	w.active = groups[min(max(saved.ActiveGroup, 0), len(groups)-1)]
	w.focusTab.Set(w.active.ActiveTab())
	if t := w.active.ActiveTab(); t != nil && saved.TreeTop > 0 {
		w.tools.revealed = t.Path
	}
	w.initHotExit()
	return w
}

func (w *Workspace) Attach(win *mygo.Window) {
	w.win = win
	w.attachUpdates(win)
	w.loadBackups()
	applog.Go(func() { w.watch(w.ctx) })
	w.reindex()
	w.refreshIgnored()
	w.dropUnrestoredViews()
}

func (w *Workspace) AttachServices() {
	w.attachGit()
	w.attachGitHub()
}

func (w *Workspace) Close() {
	w.finishCommitMessages(nil)
	w.cancel()
	w.stopBackupTimers()
	if w.search.timer != nil {
		w.search.timer.Stop()
	}
	if w.ignored.timer != nil {
		w.ignored.timer.Stop()
	}
	if w.analysisTimer != nil {
		w.analysisTimer.Stop()
	}
	if w.git != nil {
		w.git.Close()
	}
	if w.prs != nil {
		w.prs.Close()
	}
	if w.issues != nil {
		w.issues.Close()
	}
	w.abandonReviews()
	w.closeViewers()
}

func (w *Workspace) excluded(p string) bool {
	return glob.MatchAny(w.settings.Strings(settings.Exclude), filepath.ToSlash(w.rel(p)))
}

func (w *Workspace) SettingsChanged() {
	w.settingsView.Refresh()
	w.keysView.Refresh()
	w.configChanged()
	w.tree.InvalidateAll()
	w.scheduleReindex()
	w.applyGitSettings()
	w.applyIssueSettings()
	w.hotExitSettingsChanged()
}

func (w *Workspace) abs(p string) string {
	if filepath.IsAbs(p) || !onDisk(p) {
		return p
	}
	return filepath.Join(w.Root, p)
}

func (w *Workspace) rel(p string) string {
	r, err := filepath.Rel(w.Root, p)
	if err != nil || !filepath.IsLocal(r) || !onDisk(p) {
		return p
	}
	return r
}

func (w *Workspace) newID() int {
	w.nextID++
	return w.nextID
}

func (w *Workspace) newGroup() *layout.Group {
	return &layout.Group{ID: w.newID()}
}

func (w *Workspace) restoreNode(n *session.Node) *layout.Node {
	switch {
	case n == nil:
		return layout.Leaf(w.newGroup())
	case n.Group != nil:
		g := w.newGroup()
		for _, t := range n.Group.Tabs {
			p := w.abs(t.Path)
			if isVirtual(p) && w.virtual[p] == nil {
				w.pendingViews[p] = t.Title
			}
			g.Tabs = append(g.Tabs, &layout.Tab{
				ID:      w.newID(),
				Path:    p,
				Preview: t.Preview && !t.Pinned,
				Pinned:  t.Pinned,
				Restore: restorePosition(t),
			})
		}
		g.Active = min(max(n.Group.Active, 0), max(len(g.Tabs)-1, 0))
		w.restoreNav(g, n.Group)
		return layout.Leaf(g)
	case n.First == nil:
		return w.restoreNode(n.Second)
	case n.Second == nil:
		return w.restoreNode(n.First)
	}
	return &layout.Node{Vertical: n.Vertical, Percent: n.Percent, First: w.restoreNode(n.First), Second: w.restoreNode(n.Second)}
}

func (w *Workspace) Snapshot() session.Project {
	expanded := w.tree.Expanded()
	for i, p := range expanded {
		expanded[i] = w.rel(p)
	}
	p := session.Project{
		SidebarWidth:  w.sidebarWidth.Peek(),
		SidebarHidden: w.sidebarHidden.Peek(),
		Expanded:      expanded,
		Layout:        w.snapshotNode(w.layout),
		ActiveGroup:   slices.Index(w.layout.Groups(), w.active),
		LastEdit:      w.lastEditSnapshot(),
		RecentFiles:   w.snapshotRecentFiles(),
		TreeTop:       w.tree.TopRow(),
		ClosedTabs:    w.snapshotClosedViews(),
		Views:         w.views.Snapshot(),
	}
	w.snapshotTools(&p)
	w.snapshotSearch(&p)
	return p
}

func (w *Workspace) snapshotNode(n *layout.Node) *session.Node {
	if n.Group == nil {
		return &session.Node{Vertical: n.Vertical, Percent: w.nodePercent(n), First: w.snapshotNode(n.First), Second: w.snapshotNode(n.Second)}
	}
	g := &session.Group{Tabs: make([]session.Tab, 0, len(n.Group.Tabs))}
	for i, t := range n.Group.Tabs {
		if !w.restorable(t.Path) {
			continue
		}
		if i <= n.Group.Active {
			g.Active = len(g.Tabs)
		}
		g.Tabs = append(g.Tabs, w.tabState(t))
	}
	w.snapshotNav(n.Group, g)
	return &session.Node{Group: g}
}
