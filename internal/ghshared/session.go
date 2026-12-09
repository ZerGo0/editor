package ghshared

import (
	"context"
	"strings"

	"github.com/ZerGo0/editor/internal/applog"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/ZerGo0/editor/internal/host"
	"github.com/egoist/mygo/ui"
)

type Session[C any] struct {
	Host    host.Host
	Ctx     context.Context
	ConnGen int
	Wording StateWording
	phase   *ui.Signal[phaseState]
	closed  *ui.Signal[bool]
	resolve func(ctx context.Context, root, dataDir string) C
	apply   func(C)
	cancel  context.CancelFunc
}

type phaseState struct {
	phase Phase
	err   error
}

func NewSession[C any](h host.Host, w StateWording, resolve func(ctx context.Context, root, dataDir string) C, apply func(C)) Session[C] {
	ctx, cancel := context.WithCancel(context.Background())
	return Session[C]{Host: h, Ctx: ctx, Wording: w, phase: ui.NewSignalFunc[phaseState](phaseState{}, nil), closed: ui.NewSignal(false), resolve: resolve, apply: apply, cancel: cancel}
}

func (s *Session[C]) Phase() Phase { return s.phase.Get().phase }

func (s *Session[C]) PhaseErr() error { return s.phase.Get().err }

func (s *Session[C]) SetPhase(phase Phase, err error) {
	s.phase.Set(phaseState{phase: phase, err: err})
}

func (s *Session[C]) Closed() bool { return s.closed.Get() }

func (s *Session[C]) Close() {
	s.closed.Set(true)
	s.cancel()
}

func (s *Session[C]) Post(fn func()) {
	s.Host.Update(func() {
		if !s.closed.Peek() {
			fn()
		}
	})
}

func (s *Session[C]) AuthFailure(err error) {
	if IsUnauthorized(err) {
		s.SetPhase(PhaseNotLoggedIn, err)
	}
}

func (s *Session[C]) Fail(failure string, err error) {
	s.AuthFailure(err)
	s.Host.ShowError(failure, err)
}

func (s *Session[C]) Act(busy *ui.Signal[string], status, failure string, work func(ctx context.Context) (func(), error)) {
	if busy.Peek() != "" {
		return
	}
	busy.Set(status)
	applog.Go(func() {
		apply, err := work(s.Ctx)
		s.Post(func() {
			busy.Set("")
			if err != nil {
				s.Fail(failure, err)
			}
			if apply != nil {
				apply()
			}
		})
	})
}

func (s *Session[C]) PostComment(busy *ui.Signal[string], draft string, add func(ctx context.Context, body string) (github.Comment, error), posted func(github.Comment)) {
	body := strings.TrimSpace(draft)
	if body == "" {
		return
	}
	s.Act(busy, "Posting comment", "Cannot post comment", func(ctx context.Context) (func(), error) {
		comment, err := add(ctx, body)
		if err != nil {
			return nil, err
		}
		return func() { posted(comment) }, nil
	})
}

func (s *Session[C]) Connect() {
	s.ConnGen++
	gen := s.ConnGen
	s.SetPhase(PhaseLoading, nil)
	root, dataDir := s.Host.RootDir(), s.Host.UserDataDir()
	applog.Go(func() {
		conn := s.resolve(s.Ctx, root, dataDir)
		s.Post(func() {
			if gen == s.ConnGen {
				s.apply(conn)
			}
		})
	})
}

func (s *Session[C]) ReconnectIfRemoteChanged(local RemoteLister, repo github.Remote) {
	applog.Go(func() {
		remotes, err := local.Remotes(s.Ctx)
		if err != nil {
			return
		}
		if picked, _, ok := PickRemote(remotes); !ok || picked != repo {
			s.Post(s.Connect)
		}
	})
}

func Latest[C, R any](s *Session[C], gen *int, fetch func(ctx context.Context) R, apply func(R)) {
	*gen++
	current := *gen
	applog.Go(func() {
		res := fetch(s.Ctx)
		s.Post(func() {
			if current == *gen {
				apply(res)
			}
		})
	})
}
