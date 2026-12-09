package issueui

import (
	"context"

	"github.com/ZerGo0/editor/internal/ghshared"
	"github.com/ZerGo0/editor/internal/git"
	"github.com/ZerGo0/editor/internal/github"
)

type Backend interface {
	Viewer(ctx context.Context) (github.User, error)
	SearchIssues(ctx context.Context, query string, page int) (github.IssuePage, error)
	GetIssue(ctx context.Context, repo github.Remote, number int) (github.Issue, error)
	IssueComments(ctx context.Context, repo github.Remote, number int) ([]github.Comment, error)
	AddIssueComment(ctx context.Context, repo github.Remote, number int, body string) (github.Comment, error)
	CreateIssue(ctx context.Context, repo github.Remote, in github.IssueInput) (github.Issue, error)
	EditIssue(ctx context.Context, repo github.Remote, number int, edit github.IssueEdit) (github.Issue, error)
	AssignableUsers(ctx context.Context, repo github.Remote, after string) (github.UserPage, error)
	MentionableUsers(ctx context.Context, repo github.Remote, after string) (github.UserPage, error)
	Milestones(ctx context.Context, repo github.Remote) ([]github.Milestone, error)
	Labels(ctx context.Context, repo github.Remote) ([]github.Label, error)
	CreateLinkedBranch(ctx context.Context, repo github.Remote, number int, name, baseSHA string) (github.LinkedBranch, error)
}

type Local interface {
	WorkDir() string
	Remotes(ctx context.Context) ([]git.Remote, error)
	Status(ctx context.Context) (*git.Status, error)
	Branches(ctx context.Context) ([]git.Branch, error)
	OutgoingCommits(ctx context.Context) ([]git.Commit, error)
	CreateBranch(ctx context.Context, name, start string, checkout bool) error
	Checkout(ctx context.Context, ref string, force bool) error
	CheckoutNewTracking(ctx context.Context, remoteBranch string) error
	Fetch(ctx context.Context, remote string, prune bool, progress func(line string)) error
}

type Env = ghshared.Env[Backend, Local]

type cliLocal struct{ *git.Repo }

func (l cliLocal) WorkDir() string { return l.Root }

func defaultEnv() Env {
	return ghshared.DefaultEnv(func(host, token string) Backend { return github.New(host, token) }, func(repo *git.Repo) Local { return cliLocal{repo} })
}
