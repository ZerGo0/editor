package workspace

import (
	"strings"
	"testing"

	"github.com/egoist/mygo/ui"
)

func TestExplorerMenuFollowsVSCodeGroups(t *testing.T) {
	b := newMouseBed(t, map[string]string{"a.txt": "a\n", "b.txt": "b\n", "src/c.go": "package c\n"})
	b.w.ShowSideView(ExplorerView)
	b.tt.Frame()
	b.tt.Frame()
	menu := func(row string) string {
		t.Helper()
		if err := b.tt.RightClick(row); err != nil {
			t.Fatal(err)
		}
		b.tt.Frame()
		return strings.Join(b.tt.Menu(), "|")
	}
	const tail = "-|Cut|Copy|-|Copy Path|Copy Relative Path|-|Rename...|Delete"
	cases := []struct{ row, want string }{
		{"a.txt", openToSideID + "|Reveal in Finder|Open in External Terminal|-|" + selectForCompareID + "|-|Show History|" + tail},
		{"src", "New File...|New Folder...|Reveal in Finder|Open in External Terminal|-|" + findInFolderID + "|-|Cut|Copy|Paste|-|Copy Path|Copy Relative Path|-|Rename...|Delete"},
	}
	for _, c := range cases {
		if got := menu(c.row); got != c.want {
			t.Errorf("the menu of %s is\n%s\nwant\n%s", c.row, got, c.want)
		}
	}
	if err := b.tt.Click("a.txt"); err != nil {
		t.Fatal(err)
	}
	b.tt.Key(ui.Shift, ui.KeyDown)
	b.tt.Frame()
	if got := menu("a.txt"); !strings.Contains(got, "|"+compareSelectedID+"|") || strings.Contains(got, selectForCompareID) {
		t.Errorf("the menu of two selected files is %s; want %s and no %s", got, compareSelectedID, selectForCompareID)
	}
}
