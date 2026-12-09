package prui

import (
	"context"
	"fmt"
	"log"
	"maps"
	"slices"
	"sync"
	"time"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/ZerGo0/editor/internal/host"
	"github.com/egoist/mygo/ui"
)

const (
	autoRefreshInterval = 5 * time.Minute
	pageSize            = 30
	maxUserPages        = 5
)

type PRs struct {
	ghshared.Session[connection]
	env Env

	local        Local
	be           Backend
	repo         github.Remote
	remotes      map[string]github.Remote
	branchGen    int
	locals       []string
	queries      []savedQuery
	queriesSeq   int
	queriesMu    sync.Mutex
	queriesDone  int
	saved        sideMemo
	sideRestored bool
	details      map[int]*prData
	diffs        map[string]*reviewTab
	logs         map[string]*logTab
	viewer       string
	listRef      *ui.ListElement[sideRow, string]

	branch       *ui.Signal[branchInfo]
	notifs       *ui.Signal[notifState]
	current      *ui.Signal[currentPR]
	checks       *ui.Signal[map[int]checkState]
	refreshed    *ui.Signal[time.Time]
	side         *ui.Signal[*sideState]
	detailSet    *ui.Signal[int]
	createForm   *ui.Signal[*createForm]
	dialog       *ui.Signal[*dialogState]
	picker       *ui.Signal[*pickerState]
	checkoutBusy *ui.Signal[string]
	notifSel     *ui.Signal[string]
}

type currentPR struct {
	pr      *github.PullRequest
	loading bool
	loaded  bool
	err     error
	gen     int
}

func New(h host.Host) *PRs {
	return NewWith(h, defaultEnv())
}

func NewWith(h host.Host, env Env) *PRs {
	p := &PRs{
		env:          env,
		details:      map[int]*prData{},
		diffs:        map[string]*reviewTab{},
		logs:         map[string]*logTab{},
		branch:       ui.NewSignal(branchInfo{}),
		notifs:       ui.NewSignalFunc(notifState{}, nil),
		current:      ui.NewSignalFunc(currentPR{}, nil),
		checks:       ui.NewSignalFunc(map[int]checkState{}, nil),
		refreshed:    ui.NewSignal(time.Time{}),
		side:         ui.NewSignal(newSideState()),
		detailSet:    ui.NewSignal(0),
		createForm:   ui.NewSignal[*createForm](nil),
		dialog:       ui.NewSignal[*dialogState](nil),
		picker:       ui.NewSignal[*pickerState](nil),
		checkoutBusy: ui.NewSignal(""),
		notifSel:     ui.NewSignal(""),
	}
	p.Session = ghshared.NewSession(h, stateWording, p.resolveConnection, p.apply)
	ghshared.TrackState(&p.Session, sideStateKey, &p.saved, p.sideMemo)
	p.RestoreDetails(detailIDPrefix, func() github.Remote { return p.repo }, errOtherRepo, p.showRestored)
	p.Connect()
	return p
}

type connection struct {
	phase   ghshared.Phase
	err     error
	local   Local
	be      Backend
	repo    github.Remote
	remotes map[string]github.Remote
	branch  branchInfo
	locals  []string
	queries []savedQuery
}

func (p *PRs) resolveConnection(ctx context.Context, root, dataDir string) connection {
	res := ghshared.Resolve(ctx, p.env.OpenLocal, p.env.Token, root)
	if res.Phase != ghshared.PhaseReady {
		return connection{phase: res.Phase, repo: res.Repo, err: res.Err}
	}
	conn := connection{phase: ghshared.PhaseReady, local: res.Local, be: p.env.NewBackend(res.Repo.Host, res.Token), repo: res.Repo, remotes: res.Remotes}
	if branches, err := res.Local.Branches(ctx); err == nil {
		conn.branch = currentBranch(branches, res.Repo, res.Remotes)
		conn.locals = localBranchNames(branches)
	}
	queries, err := loadQueries(queriesPath(dataDir))
	if err != nil {
		log.Printf("load saved pull request queries: %v", err)
	}
	conn.queries = queries
	return conn
}

func (p *PRs) apply(conn connection) {
	p.sideMemo()
	p.local, p.be, p.repo, p.remotes = conn.local, conn.be, conn.repo, conn.remotes
	p.locals, p.queries = conn.locals, conn.queries
	p.branch.Set(conn.branch)
	p.viewer = ""
	p.notifs.Set(notifState{})
	p.side.Set(newSideState())
	p.sideRestored = false
	p.checks.Set(map[int]checkState{})
	p.details = map[int]*prData{}
	p.detailSet.Set(p.detailSet.Peek() + 1)
	p.diffs = map[string]*reviewTab{}
	p.logs = map[string]*logTab{}
	p.current.Set(currentPR{})
	p.refreshed.Set(p.env.Now())
	if conn.phase == ghshared.PhaseReady {
		p.rebuildCustom()
		p.side.Peek().restore(p.saved)
		p.sideRestored = true
		p.refreshCurrent()
		p.loadViewer()
		p.loadNotifications()
	}
	p.SetPhase(conn.phase, conn.err)
}

func (p *PRs) refresh() {
	if !p.ready() {
		p.Connect()
		return
	}
	p.ReconnectIfRemoteChanged(p.local, p.repo)
	p.refreshed.Set(p.env.Now())
	for _, s := range p.side.Peek().sections() {
		s.Update(func(d *sectionData) { d.Stale = true })
	}
	for _, d := range p.details {
		d.stale = true
		d.touch()
	}
	p.updateNotifs((*notifState).expire)
	p.readBranch(p.refreshCurrent)
}

func (p *PRs) BranchChanged() {
	if p.Closed() {
		return
	}
	switch p.Phase() {
	case ghshared.PhaseNoRepo, ghshared.PhaseNoRemote, ghshared.PhaseError:
		p.Connect()
	case ghshared.PhaseReady:
		p.readBranch(func() {
			p.refreshCurrent()
			p.branchUpdated()
		})
	}
}

func (p *PRs) readBranch(done func()) {
	p.branchGen++
	gen := p.branchGen
	local, repo, remotes := p.local, p.repo, p.remotes
	applog.Go(func() {
		branches, err := local.Branches(p.Ctx)
		var info branchInfo
		var names []string
		if err == nil {
			info = currentBranch(branches, repo, remotes)
			names = localBranchNames(branches)
		}
		p.Post(func() {
			if gen != p.branchGen {
				return
			}
			if err == nil {
				p.branch.Set(info)
				p.locals = names
			}
			done()
		})
	})
}

func (p *PRs) updateCurrent(fn func(c *currentPR)) {
	c := p.current.Peek()
	fn(&c)
	p.current.Set(c)
}

func (p *PRs) refreshCurrent() {
	cur := p.current.Peek()
	cur.gen++
	gen := cur.gen
	branch := p.branch.Peek()
	if branch.Name == "" {
		p.current.Set(currentPR{gen: gen, loaded: true})
		return
	}
	cur.loading = true
	p.current.Set(cur)
	be, repo := p.be, p.repo
	applog.Go(func() {
		pr, err := be.CurrentBranchPR(p.Ctx, repo, branch.HeadRef, branch.HeadOwner)
		var state checkState
		if err == nil && pr != nil {
			if checks, checkErr := be.Checks(p.Ctx, repo, pr.HeadSHA); checkErr == nil {
				state = summarizeChecks(checks)
			}
		}
		p.Post(func() {
			if gen != p.current.Peek().gen {
				return
			}
			p.updateCurrent(func(c *currentPR) {
				c.loading, c.loaded, c.err = false, true, err
				if err == nil {
					c.pr = pr
				}
			})
			if err != nil {
				p.AuthFailure(err)
				return
			}
			if pr != nil {
				p.setCheck(pr.Number, state)
			}
		})
	})
}

func (p *PRs) setCheck(number int, state checkState) {
	next := maps.Clone(p.checks.Peek())
	next[number] = state
	p.checks.Set(next)
}

func (p *PRs) checkOf(number int) checkState {
	return p.checks.Get()[number]
}

func (p *PRs) openCurrent() bool {
	pr := p.current.Peek().pr
	if pr == nil {
		p.Host.Notify("The current branch has no pull request.")
		return false
	}
	p.openPR(pr.Number, pr)
	return true
}

func (p *PRs) openPR(number int, preload *github.PullRequest) {
	d := p.dataFor(number)
	if preload != nil && !d.loaded {
		d.pr = *preload
		d.touch()
	}
	if !d.loaded && !d.loading {
		p.loadDetail(d)
	}
	d.openedTitle = d.pr.Title
	p.Host.OpenView(detailID(p.repo, number), detailTitle(number, d.pr.Title), func() { p.detailView(d) })
}

func (p *PRs) dataFor(number int) *prData {
	d := p.details[number]
	if d == nil {
		d = newPRData(number)
		p.details[number] = d
		p.detailSet.Set(p.detailSet.Peek() + 1)
	}
	return d
}

func (p *PRs) checkoutPR(number int, busy *ui.Signal[string]) {
	dir := p.Host.RootDir()
	checkout := p.env.Checkout
	p.Act(busy, fmt.Sprintf("Checking out #%d", number), fmt.Sprintf("Cannot check out #%d", number), func(ctx context.Context) (func(), error) {
		if err := checkout(ctx, dir, number); err != nil {
			return nil, err
		}
		return func() {
			p.Host.Notify(fmt.Sprintf("Checked out #%d", number))
			p.BranchChanged()
		}, nil
	})
}

func appendUnique(items, more []github.PullRequest) []github.PullRequest {
	for _, pr := range more {
		if !slices.ContainsFunc(items, func(x github.PullRequest) bool { return x.Number == pr.Number }) {
			items = append(items, pr)
		}
	}
	return items
}

func (p *PRs) loadViewer() {
	gen := p.ConnGen
	be := p.be
	applog.Go(func() {
		user, err := be.Viewer(p.Ctx)
		p.Post(func() {
			if err == nil && gen == p.ConnGen {
				p.viewer = user.Login
			}
		})
	})
}
