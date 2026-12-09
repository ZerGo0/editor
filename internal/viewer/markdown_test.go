package viewer

import (
	"path/filepath"
	"strings"
	"testing"

	"github.com/egoist/mygo/ui"
)

func openMarkdown(t *testing.T, name, text string) (*State, *markdownPane, *fakeHost) {
	t.Helper()
	h := newFakeHost()
	path := writeFile(t, t.TempDir(), name, []byte(text))
	s, err := Open(h, path, Markdown, Options{})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(s.Close)
	return s, s.pane.(*markdownPane), h
}

func TestMarkdownFileViewLoadsAndReloads(t *testing.T) {
	s, p, h := openMarkdown(t, "a.md", "# First")
	tt := viewTester(s)
	if !tt.HasText("Loading Markdown") {
		t.Errorf("texts: %q", tt.Texts())
	}
	settle(t, h, tt, func() bool { return !p.loading.Peek() })
	if !tt.HasText("First") || !tt.HasText("Markdown") {
		t.Errorf("texts: %q", tt.Texts())
	}
	writeFile(t, filepath.Dir(s.path), "a.md", []byte("# Second"))
	s.Reload()
	settle(t, h, tt, func() bool { return p.source.Peek() == "# Second" })
	if !tt.HasText("Second") {
		t.Errorf("texts: %q", tt.Texts())
	}
}

func TestMarkdownLinks(t *testing.T) {
	s, p, h := openMarkdown(t, "a.md", "")
	calls := recordCommands(s)
	dir := filepath.Dir(s.path)
	other := writeFile(t, dir, "other file.md", []byte("x"))

	p.link("https://example.com/page")
	if got := nextCommand(t, calls); got[0] != "open" || got[1] != "https://example.com/page" {
		t.Errorf("web link ran %v", got)
	}
	p.link("javascript:alert(1)")
	p.link("file:///etc/passwd")
	p.link("#install")
	p.link("other%20file.md#section")
	if len(h.opened) != 1 || h.opened[0].path != other {
		t.Fatalf("opened %+v, want %s", h.opened, other)
	}
	p.link("missing.md")
	if len(h.opened) != 1 || !strings.HasPrefix(h.lastNote(), "Cannot open missing.md: ") {
		t.Errorf("opened %+v note %q", h.opened, h.lastNote())
	}
	select {
	case extra := <-calls:
		t.Errorf("an unsafe link ran %v", extra)
	default:
	}
}

func TestMarkdownAnchorLinkScrollsToTheHeading(t *testing.T) {
	text := strings.Repeat("Filler paragraph.\n\n", 80) + "## Install\n\nSteps.\n"
	s, p, h := openMarkdown(t, "a.md", text)
	tt := viewTester(s)
	settle(t, h, tt, func() bool { return !p.loading.Peek() })
	if a, ok := tt.AccessByRole(ui.RoleHeading, "Install"); ok && a.Bounds.H > 0 {
		t.Fatalf("the heading shows before the link: %v", a.Bounds)
	}
	p.link("#install")
	tt.Frame()
	if a, ok := tt.AccessByRole(ui.RoleHeading, "Install"); !ok || a.Bounds.H == 0 {
		t.Errorf("the anchor link did not show the heading: %v %v", a.Bounds, ok)
	}
}
