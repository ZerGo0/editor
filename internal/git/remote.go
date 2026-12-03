package git

import (
	"context"
	"errors"
	"fmt"
	"regexp"
	"strings"
)

const (
	remoteFetchSuffix = " (fetch)"
	remotePushSuffix  = " (push)"
	upstreamRef       = "@{upstream}"
	rebasedMarker     = "="
)

var (
	noUpstreamPush = regexp.MustCompile(`(?m)^fatal: The current branch .* has no upstream branch`)
	tagClobber     = regexp.MustCompile(`(?m)^ ! \[rejected\]\s+(\S+)\s+->\s+(\S+)\s+\(would clobber existing tag\)$`)
)

type Remote struct {
	Name     string
	FetchURL string
	PushURL  string
}

type ForceMode int

const (
	ForceNone ForceMode = iota
	ForceAlways
	ForceWithLease
	ForceWithLeaseIfIncludes
)

type PullOptions struct {
	Rebase    bool
	FFOnly    bool
	Tags      bool
	AutoStash bool
	Remote    string
	Branch    string
	Progress  func(line string)
}

type PushOptions struct {
	Remote      string
	Branch      string
	SetUpstream bool
	Force       ForceMode
	FollowTags  bool
	Tags        bool
	Progress    func(line string)
}

func (r *Repo) Remotes(ctx context.Context) ([]Remote, error) {
	out, err := r.readText(ctx, "remote", "-v")
	if err != nil {
		return nil, err
	}
	return parseRemotes(out)
}

func parseRemotes(text string) ([]Remote, error) {
	var remotes []Remote
	index := make(map[string]int)
	for _, line := range strings.Split(text, "\n") {
		if line == "" {
			continue
		}
		name, rest, ok := strings.Cut(line, "\t")
		if !ok {
			return nil, fmt.Errorf("git remote: malformed line %q", line)
		}
		i, seen := index[name]
		if !seen {
			i = len(remotes)
			index[name] = i
			remotes = append(remotes, Remote{Name: name})
		}
		switch {
		case strings.HasSuffix(rest, remoteFetchSuffix):
			remotes[i].FetchURL = strings.TrimSuffix(rest, remoteFetchSuffix)
		case strings.HasSuffix(rest, remotePushSuffix):
			remotes[i].PushURL = strings.TrimSuffix(rest, remotePushSuffix)
		default:
			return nil, fmt.Errorf("git remote: malformed line %q", line)
		}
	}
	return remotes, nil
}

func progressArgs(progress func(string)) []string {
	if progress == nil {
		return nil
	}
	return []string{progressFlag}
}

func (r *Repo) Fetch(ctx context.Context, remote string, prune bool, progress func(line string)) error {
	var target []string
	if remote != "" {
		if err := checkRef(remote); err != nil {
			return err
		}
		target = []string{remote}
	}
	return r.fetch(ctx, target, prune, progress)
}

func (r *Repo) FetchAll(ctx context.Context, prune bool, progress func(line string)) error {
	return r.fetch(ctx, []string{"--all"}, prune, progress)
}

func (r *Repo) fetch(ctx context.Context, target []string, prune bool, progress func(line string)) error {
	args := append([]string{"fetch"}, progressArgs(progress)...)
	args = append(args, target...)
	if prune {
		args = append(args, "--prune")
	}
	_, err := r.run(ctx, call{progress: progress}, args...)
	return err
}

func (r *Repo) FetchTags(ctx context.Context, remote string, tags []string) error {
	if err := checkRef(remote); err != nil {
		return err
	}
	args := []string{"fetch", "--force", remote}
	for _, tag := range tags {
		if err := checkRef(tag); err != nil {
			return err
		}
		args = append(args, "refs/tags/"+tag+":refs/tags/"+tag)
	}
	_, err := r.write(ctx, args...)
	return err
}

func TagConflicts(err error) []string {
	var ge *Error
	if !errors.As(err, &ge) {
		return nil
	}
	var tags []string
	for _, m := range tagClobber.FindAllStringSubmatch(ge.Stderr, -1) {
		tags = append(tags, m[1])
	}
	return tags
}

func (r *Repo) LooksRebased(ctx context.Context, branch string) bool {
	if branch != "" && checkRef(branch) != nil {
		return false
	}
	out, err := r.read(ctx, "log", "--oneline", "--cherry", branch+"..."+branch+upstreamRef, "--")
	return err == nil && strings.HasPrefix(string(out), rebasedMarker)
}

func (r *Repo) Pull(ctx context.Context, o PullOptions) (OpResult, error) {
	if o.Rebase && o.FFOnly {
		return OpResult{}, errors.New("git pull: rebase and fast-forward only are exclusive")
	}
	args := append([]string{"pull"}, progressArgs(o.Progress)...)
	if o.Tags {
		args = append(args, "--tags")
	}
	if o.AutoStash {
		args = append(args, "--autostash")
	}
	switch {
	case o.Rebase:
		args = append(args, "-r")
	case o.FFOnly:
		args = append(args, "--ff-only")
	}
	if o.Remote != "" && o.Branch != "" {
		if err := checkRef(o.Remote); err != nil {
			return OpResult{}, err
		}
		if err := checkRef(o.Branch); err != nil {
			return OpResult{}, err
		}
		args = append(args, o.Remote, o.Branch)
	}
	out, err := r.run(ctx, call{progress: o.Progress}, args...)
	return r.finishOp(ctx, out, err)
}

func (r *Repo) Push(ctx context.Context, o PushOptions) error {
	args := append([]string{"push"}, progressArgs(o.Progress)...)
	switch o.Force {
	case ForceAlways:
		args = append(args, "--force")
	case ForceWithLease:
		args = append(args, "--force-with-lease")
	case ForceWithLeaseIfIncludes:
		args = append(args, "--force-with-lease", "--force-if-includes")
	}
	if o.SetUpstream {
		args = append(args, "-u")
	}
	if o.FollowTags {
		args = append(args, "--follow-tags")
	}
	if o.Tags {
		args = append(args, "--tags")
	}
	branch := o.Branch
	if branch == "" && o.Remote != "" && o.SetUpstream {
		branch = "HEAD"
	}
	if o.Remote != "" {
		if err := checkRef(o.Remote); err != nil {
			return err
		}
		args = append(args, o.Remote)
		if branch != "" {
			if err := checkRef(branch); err != nil {
				return err
			}
			args = append(args, branch)
		}
	}
	_, err := r.run(ctx, call{progress: o.Progress}, args...)
	var ge *Error
	if errors.As(err, &ge) && noUpstreamPush.MatchString(ge.Stderr) {
		return fmt.Errorf("%w: %w", ErrNoUpstream, err)
	}
	return err
}

func (r *Repo) hasUpstream(ctx context.Context) (bool, error) {
	_, err := r.read(ctx, "rev-parse", "--verify", "--quiet", upstreamRef)
	if err == nil {
		return true, nil
	}
	if exitCodeIs(err, 1) {
		return false, nil
	}
	return false, err
}

func (r *Repo) OutgoingCommits(ctx context.Context) ([]Commit, error) {
	ok, err := r.hasUpstream(ctx)
	if err != nil {
		return nil, err
	}
	if !ok {
		return r.logRaw(ctx, []string{"HEAD", "--not", "--remotes", "--"})
	}
	return r.logRaw(ctx, []string{upstreamRef + "..HEAD", "--"})
}

func (r *Repo) IncomingCommits(ctx context.Context) ([]Commit, error) {
	ok, err := r.hasUpstream(ctx)
	if err != nil {
		return nil, err
	}
	if !ok {
		return nil, ErrNoUpstream
	}
	return r.logRaw(ctx, []string{"HEAD.." + upstreamRef, "--"})
}
