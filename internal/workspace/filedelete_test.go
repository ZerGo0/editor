package workspace

import (
	"fmt"
	"testing"
)

func TestDeleteMessageFollowsVSCode(t *testing.T) {
	many := make([]string, maxConfirmFiles+2)
	for i := range many {
		many[i] = fmt.Sprintf("/r/f%d.txt", i)
	}
	cases := []struct {
		r               deleteRequest
		message, detail string
	}{
		{deleteRequest{paths: []string{"/r/a.txt"}, useTrash: true}, "Are you sure you want to delete 'a.txt'?", ""},
		{deleteRequest{paths: []string{"/r/src"}, folders: 1}, "Are you sure you want to permanently delete 'src' and its contents?", ""},
		{deleteRequest{paths: []string{"/r/a.txt", "/r/src"}, folders: 1, useTrash: true},
			"Are you sure you want to delete the following 2 files/directories and their contents?", "a.txt\nsrc\n"},
		{deleteRequest{paths: []string{"/r/x", "/r/y"}, folders: 2, useTrash: true},
			"Are you sure you want to delete the following 2 directories and their contents?", "x\ny\n"},
		{deleteRequest{paths: many}, "Are you sure you want to permanently delete the following 12 files?",
			"f0.txt\nf1.txt\nf2.txt\nf3.txt\nf4.txt\nf5.txt\nf6.txt\nf7.txt\nf8.txt\nf9.txt\n...2 additional files not shown\n"},
	}
	for _, c := range cases {
		if message, detail := deleteMessage(c.r); message != c.message || detail != c.detail {
			t.Errorf("deleteMessage(%v) = %q, %q; want %q, %q", c.r.paths, message, detail, c.message, c.detail)
		}
	}
	if got, want := dirtyDeleteMessage(deleteRequest{paths: []string{"/r/src"}, folders: 1, dirty: 2}), "You are deleting a folder src with unsaved changes in 2 files. Do you want to continue?"; got != want {
		t.Errorf("dirtyDeleteMessage = %q; want %q", got, want)
	}
}
