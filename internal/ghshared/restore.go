package ghshared

import (
	"strconv"
	"strings"

	"github.com/ZerGo0/editor/internal/design/detail"
	"github.com/ZerGo0/editor/internal/github"
	"github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const detailIDParts = 4

type DetailRef struct {
	Owner, Name string
	Number      int
}

type restoredState int

const (
	restoredClosed restoredState = iota
	restoredLoading
	restoredNotReady
	restoredOtherRepo
	restoredReady
)

func ParseDetailID(prefix, id string) (DetailRef, bool) {
	parts := strings.Split(id, "/")
	if len(parts) != detailIDParts || parts[0] != prefix {
		return DetailRef{}, false
	}
	n, err := strconv.Atoi(parts[3])
	if err != nil || n <= 0 {
		return DetailRef{}, false
	}
	return DetailRef{Owner: parts[1], Name: parts[2], Number: n}, true
}

func (s *Session[C]) RestoreDetails(prefix string, repo func() github.Remote, otherRepo error, show func(number int)) {
	s.Host.RestoreViews(prefix+"/", func(id, _ string) (func(), bool) {
		ref, ok := ParseDetailID(prefix, id)
		if !ok {
			return nil, false
		}
		return func() { s.restoredDetail(repo, ref, otherRepo, show) }, true
	})
}

func (s *Session[C]) restoredDetail(repo func() github.Remote, ref DetailRef, otherRepo error, show func(number int)) {
	ui.DynamicOn(func() restoredState { return s.restoredState(repo(), ref) }, func(st restoredState) {
		switch st {
		case restoredLoading:
			detail.Page(func() { DetailLoading(ref.Number) })
		case restoredNotReady:
			detail.Page(func() {
				StateView(func() StateMessage { return s.StateMessage(repo().Host) }, s.Connect).Style(style.Grow(1))
			})
		case restoredOtherRepo:
			detail.Page(func() { DetailLoadFailed(ref.Number, otherRepo, nil) })
		case restoredReady:
			show(ref.Number)
		}
	})
}

func (s *Session[C]) restoredState(repo github.Remote, ref DetailRef) restoredState {
	phase := s.Phase()
	switch {
	case s.Closed():
		return restoredClosed
	case phase == PhaseLoading:
		return restoredLoading
	case phase != PhaseReady:
		return restoredNotReady
	case !strings.EqualFold(repo.Owner, ref.Owner) || !strings.EqualFold(repo.Name, ref.Name):
		return restoredOtherRepo
	}
	return restoredReady
}
