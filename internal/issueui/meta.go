package issueui

import (
	"context"
	"slices"
	"sync"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/github"
)

const maxUserPages = 5

type metaState struct {
	labels     []github.Label
	milestones []github.Milestone
	users      []github.User
	loading    bool
	loaded     bool
	err        error
	gen        int
}

type metaResult struct {
	labels     []github.Label
	milestones []github.Milestone
	users      []github.User
	err        error
}

func collectUsers(ctx context.Context, fetch func(ctx context.Context, after string) (github.UserPage, error)) ([]github.User, error) {
	var users []github.User
	after := ""
	for range maxUserPages {
		page, err := fetch(ctx, after)
		if err != nil {
			return users, err
		}
		users = append(users, page.Users...)
		if page.Next == "" {
			break
		}
		after = page.Next
	}
	return users, nil
}

func fetchMeta(ctx context.Context, be Backend, repo github.Remote) metaResult {
	var res metaResult
	var mu sync.Mutex
	var wg sync.WaitGroup
	fail := func(err error) {
		if err == nil {
			return
		}
		mu.Lock()
		defer mu.Unlock()
		if res.err == nil {
			res.err = err
		}
	}
	run := func(fn func() error) {
		wg.Add(1)
		applog.Go(func() {
			defer wg.Done()
			fail(fn())
		})
	}
	run(func() (err error) { res.labels, err = be.Labels(ctx, repo); return })
	run(func() (err error) { res.milestones, err = be.Milestones(ctx, repo); return })
	run(func() (err error) {
		res.users, err = collectUsers(ctx, func(ctx context.Context, after string) (github.UserPage, error) {
			return be.AssignableUsers(ctx, repo, after)
		})
		return
	})
	wg.Wait()
	return res
}

func (i *Issues) ensureMeta() {
	if m := i.meta.Peek(); !m.loaded && !m.loading {
		i.loadMeta()
	}
}

func (i *Issues) loadMeta() {
	m := i.meta.Peek()
	m.gen++
	gen := m.gen
	m.loading, m.err = true, nil
	i.meta.Set(m)
	be, repo := i.be, i.repo
	applog.Go(func() {
		res := fetchMeta(i.Ctx, be, repo)
		i.Post(func() {
			m := i.meta.Peek()
			if gen != m.gen {
				return
			}
			m.loading, m.loaded, m.err = false, true, res.err
			m.labels, m.milestones, m.users = res.labels, res.milestones, res.users
			i.meta.Set(m)
			i.AuthFailure(res.err)
		})
	})
}

func (m metaState) labelNames() []string {
	names := make([]string, 0, len(m.labels))
	for _, l := range m.labels {
		names = append(names, l.Name)
	}
	return names
}

func (m metaState) userLogins() []string {
	logins := make([]string, 0, len(m.users))
	for _, u := range m.users {
		logins = append(logins, u.Login)
	}
	return logins
}

func (m metaState) milestoneOptions() []string {
	options := []string{noMilestoneOption}
	for _, ms := range m.milestones {
		options = append(options, ms.Title)
	}
	return options
}

func (m metaState) milestoneNumber(title string) int {
	if at := slices.IndexFunc(m.milestones, func(ms github.Milestone) bool { return ms.Title == title }); at >= 0 {
		return m.milestones[at].Number
	}
	return 0
}
