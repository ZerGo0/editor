package finder

import (
	"slices"
	"testing"
)

func TestFilesTabKeepsMatchesForATrailingColon(t *testing.T) {
	f := newFixture(t, demoProject)
	f.open(TabFiles, "main.go")
	want := f.labels()
	if len(want) == 0 {
		t.Fatal("no matches for main.go")
	}
	f.open(TabFiles, "main.go:")
	if got := f.labels(); !slices.Equal(got, want) {
		t.Fatalf("main.go: lists %v, want %v", got, want)
	}
}
