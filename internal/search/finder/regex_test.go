package finder

import (
	"slices"
	"testing"

	"github.com/ZerGo0/editor/internal/design/token"
	"github.com/egoist/mygo/ui"
)

const minEmptyTitleWidth = 100

func TestInvalidRegexClearsThePreviousResults(t *testing.T) {
	f := newFixture(t, demoProject)
	f.open(TabText, "")
	f.click("Use Regular Expression")
	f.setQuery("need[l]e")
	if len(f.dialog.rows) == 0 {
		t.Fatal("the valid pattern found nothing")
	}
	f.setQuery("(abc[")
	if f.dialog.queryError() == "" {
		t.Fatal("an invalid regular expression shows no error")
	}
	if got := f.labels(); len(got) != 0 || len(f.dialog.rows) != 0 {
		t.Fatalf("the invalid pattern keeps the results %v", got)
	}
}

func TestTurningWholeWordOffSearchesEveryFileAgain(t *testing.T) {
	f := newFixture(t, map[string]string{"a.go": "fun x\n", "b.go": "func y\n"})
	f.open(TabText, "")
	f.click("Match Whole Word")
	f.setQuery("fun")
	if got := f.labels(); len(got) != 1 {
		t.Fatalf("whole word found %v (groups %v), want only a.go", got, f.groups())
	}
	f.click("Match Whole Word")
	f.settle()
	if got := f.labels(); len(got) != 2 {
		t.Fatalf("without whole word found %v, want a.go and b.go", got)
	}
}

func TestEmptyStateKeepsItsWidthWithRegexOn(t *testing.T) {
	for _, regex := range []bool{false, true} {
		f := newFixture(t, demoProject)
		f.open(TabText, "")
		if regex {
			f.click("Use Regular Expression")
		}
		f.setQuery("needle")
		if len(f.dialog.rows) == 0 {
			t.Fatalf("regex %v: the query found nothing", regex)
		}
		f.setQuery("zzqqxxnomatc")
		f.tt.Type("h")
		f.tt.Frame()
		f.tt.Advance(token.SpinnerDelay)
		f.tt.Frame()
		if !f.tt.HasText(searchingText) {
			t.Fatalf("regex %v: the slow search shows no loading state", regex)
		}
		f.settle()
		r, ok := f.tt.Find(noMatchingResults)
		if !ok {
			t.Fatalf("regex %v: no empty state", regex)
		}
		if r.W < minEmptyTitleWidth {
			t.Fatalf("regex %v: the empty state is %v px wide", regex, r.W)
		}
	}
}

func TestQuickOpenLineSuffixOpensTheFileAtTheLine(t *testing.T) {
	for _, query := range []string{"readme.md:2", "readme:2", "readme.md :2"} {
		f := newFixture(t, demoProject)
		f.open(TabFiles, "")
		f.setQuery(query)
		if got := f.labels(); !slices.Equal(got, []string{"readme.md"}) {
			t.Fatalf("%q: results %v", query, got)
		}
		f.key(0, ui.KeyEnter)
		if len(f.opened) != 1 || f.opened[0].Path != f.path("docs/readme.md") || !f.opened[0].HasRange || f.opened[0].Start.Line != 1 {
			t.Fatalf("%q: opened %+v", query, f.opened)
		}
	}
}
