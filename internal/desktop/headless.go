package desktop

import "sync"

type Headless struct {
	AcceptDialogs bool
	TrashDir      string
}

var (
	headless  *Headless
	clipMu    sync.Mutex
	clipboard string
)

func SetHeadless(h Headless) {
	headless = &h
}

func IsHeadless() bool {
	return headless != nil
}
