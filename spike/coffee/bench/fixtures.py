from pathlib import Path

SMALL_LINES = 1_000
LARGE_LINES = 1_000_000
BLOCK = """// Add counts one more item under name.
func (s *Store) Add(name string, count int) error {
\tif count < 0 {
\t\treturn fmt.Errorf("bad count %d\\n", count)
\t}
\ts.items[name] += count
\ts.total = s.total*2 + 0x1F
\treturn nil
}

""".splitlines(keepends=True)
HEAD = """package store

import "fmt"

/* Store keeps a count
   for each name. */
type Store struct {
\titems map[string]int
\ttotal int
}

""".splitlines(keepends=True)


def go_file(lines):
    body = lines - len(HEAD)
    blocks = body // len(BLOCK) + 1
    return "".join(HEAD + (BLOCK * blocks)[:body])


def create(folder):
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "internal" / "store").mkdir(parents=True, exist_ok=True)
    (folder / "internal" / "store" / "extra.go").write_text("package store\n")
    (folder / "go.mod").write_text("module example.com/store\n\ngo 1.27\n")
    (folder / "small.go").write_text(go_file(SMALL_LINES))
    (folder / "large.go").write_text(go_file(LARGE_LINES))
    (folder / "check.go").write_text("package store\n")
    (folder / "open-me.go").write_text("package store\n")
    return Path(folder)
