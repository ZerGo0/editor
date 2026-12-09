package issueui

import "errors"

const detailIDPrefix = "issue"

var errOtherRepo = errors.New("This issue belongs to another repository.")

const sideStateKey = "issueui.side"

type sideMemo struct {
	Open map[string]bool `json:"open,omitempty"`
}

func (i *Issues) sideMemo() sideMemo {
	side := i.side.Peek()
	if side == nil {
		return i.saved
	}
	if i.saved.Open == nil {
		i.saved.Open = map[string]bool{}
	}
	for _, s := range side.sections {
		i.saved.Open[s.ID] = s.Open.Peek()
	}
	return i.saved
}

func (i *Issues) resetSide() {
	i.sideMemo()
	side := newSideState(i.settings.Queries)
	for _, s := range side.sections {
		if open, ok := i.saved.Open[s.ID]; ok {
			s.Open.Set(open)
		}
	}
	i.side.Set(side)
}
