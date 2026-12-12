package issueui

import (
	"context"
	"fmt"
	"log"
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/design/action"
	"github.com/ZerGo0/editor/internal/design/chrome"
	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/ZerGo0/editor/internal/icons"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
)

const (
	maxCompletions      = 50
	completionDocLength = 300
	recentIssuesQuery   = "repo:${owner}/${repository} sort:updated-desc"
)

type workingRuntime struct {
	busy *ui.Signal[string]
}

type mentionState struct {
	users         []github.User
	usersLoading  bool
	usersLoaded   bool
	issues        []github.Issue
	issuesLoading bool
	issuesLoaded  bool
}

func (i *Issues) plan(prevBase string) workPlan {
	return workPlan{be: i.be, local: i.local, repo: i.repo, remote: ghshared.RemoteNameFor(i.remotes, i.repo), user: i.user, settings: i.settings, prevBase: prevBase}
}

// TECHDEBT: Writes the small state file on the UI thread; move it to a goroutine if the state grows.
func (i *Issues) saveWork() {
	if err := saveWork(i.Host.UserDataDir(), i.repo, i.work.Peek()); err != nil {
		i.Host.ShowError("Cannot save the working issue", err)
	}
}

func (i *Issues) startWorkingAction() {
	if !i.requireReady() {
		return
	}
	if issue := i.selectedIssue(); issue != nil {
		i.startWorking(issue.Number, issue)
		return
	}
	i.Host.Ask("Start Working on Issue", "Start Working", "", func(value string) error {
		number, err := parseIssueNumber(value)
		if err != nil {
			return err
		}
		i.startWorking(number, nil)
		return nil
	})
}

func (i *Issues) startWorking(number int, preload *github.Issue) {
	if !i.requireReady() {
		return
	}
	if active := i.work.Peek().Active; active != nil && active.Number == number {
		i.Host.Notify(fmt.Sprintf("You are already working on #%d.", number))
		return
	}
	prev, _ := i.work.Peek().previous(number)
	plan := i.plan(prev.Base)
	var known *github.Issue
	if preload != nil {
		copied := *preload
		known = &copied
	}
	i.Act(i.working.busy, fmt.Sprintf("Starting work on #%d", number), fmt.Sprintf("Cannot start working on #%d", number), func(ctx context.Context) (func(), error) {
		issue := known
		if issue == nil {
			fetched, err := plan.be.GetIssue(ctx, plan.repo, number)
			if err != nil {
				return nil, err
			}
			issue = &fetched
		}
		out, err := plan.start(ctx, *issue)
		if err != nil {
			return nil, err
		}
		return func() { i.finishStart(out) }, nil
	})
}

func (i *Issues) updateWork(fn func(w *workState)) {
	w := i.work.Peek()
	fn(&w)
	i.work.Set(w)
	i.saveWork()
}

func (i *Issues) finishStart(out startOutcome) {
	i.updateWork(func(w *workState) { w.activate(out.item) })
	if d := i.details[out.item.Number]; d != nil && d.st.Peek().loaded {
		d.update(func(st *detailState) {
			out.issue.LinkedPRs = st.issue.LinkedPRs
			st.issue = out.issue
		})
	}
	i.markListsStale()
	notice := fmt.Sprintf("Working on #%d in branch %s", out.item.Number, out.item.Branch)
	if len(out.warnings) > 0 {
		notice += ". " + strings.Join(out.warnings, " ")
	}
	i.Host.Notify(notice)
}

func (i *Issues) stopWorking() {
	active := i.work.Peek().Active
	if active == nil {
		i.Host.Notify("You are not working on an issue.")
		return
	}
	item := *active
	local := i.local
	i.working.busy.Set("Stopping work")
	applog.Go(func() {
		var err error
		if item.Base != "" {
			err = switchBack(i.Ctx, local, item)
		}
		i.Post(func() {
			i.working.busy.Set("")
			i.updateWork((*workState).deactivate)
			if err != nil {
				i.Host.ShowError("Cannot switch back to "+item.Base, err)
			}
			i.Host.Notify(fmt.Sprintf("Stopped working on #%d", item.Number))
		})
	})
}

func switchBack(ctx context.Context, local Local, item workItem) error {
	status, err := local.Status(ctx)
	if err != nil {
		return err
	}
	if status.Branch != item.Branch {
		return nil
	}
	return local.Checkout(ctx, item.Base, false)
}

func (i *Issues) continueWorkingAction() {
	if !i.requireReady() {
		return
	}
	work := i.work.Peek()
	if active := work.Active; active != nil {
		i.Host.Notify(fmt.Sprintf("You are already working on #%d.", active.Number))
		return
	}
	if len(work.Recent) == 0 {
		i.Host.Notify("No earlier issue to continue. Start working on an issue first.")
		return
	}
	i.Host.Ask("Continue Working on Issue", "Continue Working", strconv.Itoa(work.Recent[0].Number), func(value string) error {
		number, err := parseIssueNumber(value)
		if err != nil {
			return err
		}
		item, ok := i.work.Peek().previous(number)
		if !ok {
			return fmt.Errorf("You have not worked on #%d. Use Start Working instead.", number)
		}
		i.continueWorking(item)
		return nil
	})
}

func (i *Issues) continueWorking(item workItem) {
	if !i.requireReady() {
		return
	}
	plan := i.plan(item.Base)
	i.Act(i.working.busy, fmt.Sprintf("Continuing work on #%d", item.Number), fmt.Sprintf("Cannot continue working on #%d", item.Number), func(ctx context.Context) (func(), error) {
		branch, _, err := plan.ensureBranch(ctx, item.Branch, item.Number, false)
		if err != nil {
			return nil, err
		}
		item.Branch = branch
		return func() {
			i.updateWork(func(w *workState) { w.activate(item) })
			i.Host.Notify(fmt.Sprintf("Working on #%d in branch %s", item.Number, item.Branch))
		}, nil
	})
}

func (i *Issues) BranchChanged() {
	if i.Closed() || !i.ready() || i.work.Peek().Active == nil {
		return
	}
	local, active := i.local, *i.work.Peek().Active
	applog.Go(func() {
		status, err := local.Status(i.Ctx)
		i.Post(func() {
			current := i.work.Peek().Active
			if err != nil || current == nil || current.Number != active.Number || status.Branch == current.Branch {
				return
			}
			i.updateWork((*workState).deactivate)
		})
	})
}

func (i *Issues) CommitTemplate() string {
	active := i.work.Get().Active
	if active == nil || !i.ready() {
		return ""
	}
	return commitMessage(i.settings.WorkingIssueFormatSCM, templateVars{User: i.user, Owner: i.repo.Owner, Repo: i.repo.Name, Number: active.Number, Title: active.Title})
}

func (i *Issues) StatusItems() {
	ui.DynamicOn(func() workItem {
		active := i.work.Get().Active
		if i.Closed() || !i.ready() || active == nil {
			return workItem{}
		}
		return *active
	}, func(active workItem) {
		if active.Number == 0 {
			return
		}
		number := active.Number
		label := fmt.Sprintf("Working on issue #%d", number)
		b := chrome.StatusItem("#"+strconv.Itoa(number), chrome.StatusOptions{Icon: icons.GitBranch, Label: label, Tooltip: label + ": " + active.Title,
			OnClick: func() { i.openIssue(number, nil) }})
		b.ContextMenu(func(m *ui.Menu) {
			action.Item(m, "Open Issue", action.ItemOptions{}).OnClick(func() { i.openIssue(number, nil) })
			action.Item(m, "Stop Working", action.ItemOptions{Disabled: i.working.busy.Peek() != ""}).OnClick(i.stopWorking)
		})
	})
}

func (i *Issues) ensureCompletionData() {
	if !i.mention.usersLoaded && !i.mention.usersLoading {
		i.mention.usersLoading = true
		be, repo := i.be, i.repo
		applog.Go(func() {
			users, err := collectUsers(i.Ctx, func(ctx context.Context, after string) (github.UserPage, error) {
				return be.MentionableUsers(ctx, repo, after)
			})
			if err != nil {
				log.Printf("load mentionable users: %v", err)
			}
			i.Post(func() {
				i.mention.users, i.mention.usersLoading, i.mention.usersLoaded = users, false, true
			})
		})
	}
	if !i.mention.issuesLoaded && !i.mention.issuesLoading {
		i.mention.issuesLoading = true
		be, query := i.be, i.expandQuery(recentIssuesQuery)
		applog.Go(func() {
			page, err := be.SearchIssues(i.Ctx, query, 1)
			if err != nil {
				log.Printf("load recent issues: %v", err)
			}
			i.Post(func() {
				i.mention.issues, i.mention.issuesLoading, i.mention.issuesLoaded = page.Issues, false, true
			})
		})
	}
}

func (i *Issues) Completions(prefix string) []editor.Completion {
	if i.Closed() || !i.ready() || prefix == "" {
		return nil
	}
	i.ensureCompletionData()
	switch prefix[0] {
	case '#':
		return issueCompletions(append(i.allKnownIssues(), i.mention.issues...), prefix[1:])
	case '@':
		return userCompletions(i.mention.users, prefix[1:])
	}
	return nil
}
