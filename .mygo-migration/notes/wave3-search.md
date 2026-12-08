# Wave 3: search (references, files, textsearch)

Packages: internal/search/references, internal/search/files, internal/search/textsearch.
No code change was needed. These packages have no UI; they use only ui/editor types (editor.Token, TokenKind, Language, Snapshot), which in 1.0 are aliases of ui/syntax or unchanged.
Each package: `go vet -gcflags=-e` clean, `go test` passes (files has no tests), gofmt clean, `go tool mygo vet` clean, no `TODO(mygo 1.0)`.

## Exported API changes
- None.

## Checked silent changes
- `editor.Language.Highlighter` is gone in 1.0 (a highlighter is now a `HighlighterFunc` set as `Tokenizer`). references.lineTokens calls `lang.Tokenizer.Tokenize` line by line. The repo never set `Highlighter` (at HEAD or now), so the result is the same. If a later package sets a `HighlighterFunc` as a language's Tokenizer, check how `HighlighterFunc.Tokenize` behaves before you rely on references' comment/string filter for that language.

## Open items
- None.
