package quickinput

import s "github.com/egoist/mygo/style"

func (st *State) Move(delta, n int) {
	if n == 0 {
		st.Selected.Set(none)
		return
	}
	at := (st.Selected.Peek() + delta + n) % n
	st.Selected.Set(at)
	if st.list != nil {
		st.list.ScrollTo(at, 0)
	}
}

func (st *State) Reset(query string) {
	st.Query.Set(query)
	st.Selected.Set(0)
	if st.list != nil {
		st.list.ScrollTo(0, s.Start)
	}
}
