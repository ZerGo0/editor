package feedback

import (
	"strings"

	"github.com/ZerGo0/editor/internal/design/token"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

const (
	placeholderInk      = "x"
	placeholderCapStart = "\uE000"
	placeholderCapEnd   = "\uE001"
)

var (
	placeholderWords = []int{7, 4, 9, 3, 6, 11, 5, 8, 2, 6, 10, 4}
	skeletonWrap     = s.Of(s.Width(s.Fill), s.MinHeight(0), s.Overflow(s.Clip))
	skeletonInner    = s.Of(s.Background(s.Transparent), s.Width(s.Fill), s.Grow(1), s.MinHeight(0), s.Font(token.FontSkeleton))
)

func Skeleton(label string, body func()) ui.Element {
	p := token.Of()
	wrap := ui.Column().Style(skeletonWrap)
	if p.IsSkeleton() {
		return wrap.Children(body)
	}
	shown := pastDelay()
	return wrap.Role(ui.RoleProgress).Busy(true).Label(label).Children(func() {
		ui.Themed(p.Skeleton().Theme()).Style(skeletonInner, s.Invisible(func() bool { return !shown.Get() })).
			IgnoreInput(true).AccessHidden(true).Children(body)
	})
}

func Placeholder(seed, words int) string { return placeholder(seed, words, placeholderInk) }

func placeholder(seed, words int, ink string) string {
	n := 0
	for i := range words {
		n += placeholderWords[(seed*words+i)%len(placeholderWords)]
	}
	return placeholderCapStart + strings.Repeat(ink, n) + placeholderCapEnd
}
