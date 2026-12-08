# MyGo 1.0 migration playbook (editor repo)

Repository: /Users/zergo0/code/editor (Go, module github.com/ZerGo0/editor), branch ZerGo0/Dev-2.
go.mod is already on github.com/egoist/mygo v1.0.0-beta.6. `go tool mygo migrate-ui -write` already ran on the whole repo:
it did the mechanical rewrites and left `// TODO(mygo 1.0): ...` comments where a person must decide.
The full list of TODOs as the tool printed them: /Users/zergo0/code/editor/.mygo-migration/migrate-todos.txt

MyGo 1.0 source and docs (read them, they are the reference):
- Module dir: /Users/zergo0/go/pkg/mod/github.com/egoist/mygo@v1.0.0-beta.6
- Migration guide: /Users/zergo0/go/pkg/mod/github.com/egoist/mygo@v1.0.0-beta.6/docs/ui/migration.md (read "What changed at a glance", "Silent changes", "Key steps", "Common pitfalls" first)
- Guides: /Users/zergo0/go/pkg/mod/github.com/egoist/mygo@v1.0.0-beta.6/docs/ui/views.md, data.md, styling.md, layout.md, list.md, tree.md, testing.md, custom-widgets.md, overlays.md, tooltip.md, menu-button.md, context-menu.md, text.md, scroll.md, drawing.md, input.md, performance.md
- ui/editor (code editor) changes: "ui/editor: set a field, then call Refresh" in migration.md, and the package source /Users/zergo0/go/pkg/mod/github.com/egoist/mygo@v1.0.0-beta.6/ui/editor
- When in doubt about an API, read the source in /Users/zergo0/go/pkg/mod/github.com/egoist/mygo@v1.0.0-beta.6/ui and /Users/zergo0/go/pkg/mod/github.com/egoist/mygo@v1.0.0-beta.6/style (grep for the func). Go 1.27: methods can be generic (e.g. `func (el Element) Disabled[V BoolValue](v V) Element`).

## The model in one paragraph
A view (`func()`) runs ONCE. Elements last while mounted. State that changes lives in signals (`ui.NewSignal`, `ui.NewSignalFunc` for slices/maps/structs with slices, `ui.NewMemo`, `ui.NewStore`). Properties and style attributes take a value (set once) or a signal/memo/func (a binding that re-runs when the signals it read change). Plain `if`/`for`/`switch` in a view body run once: structure that depends on state uses `ui.Show`, `ui.For`, `ui.Dynamic`, `ui.DynamicOn`, or `ui.List`/`ui.Tree` for long collections. Events are handlers (`OnClick`, `OnKey`, `ui.Shortcut`, `OnSubmit`, `OnHover`, `OnPointer`...). IMPORTANT: a binding that reads a plain Go struct field never re-runs when the field changes; only signal reads are tracked.

## Repo conventions for this migration (follow them so all packages match)
1. No `c *ui.Context` parameters. Call `c := ui.Current()` at the top of the component or in the handler when you need window services (Post, After, Clipboard, Toast, OpenURL, Now, Theme, Modifiers...). Capture `c` BEFORE starting a goroutine; change signals from goroutines with `c.Post(func(){...})`.
2. Palette: `p := token.Of()` once at the start of a component and use its concrete colors in styles (`s.Background(p.List.Hover)`). token.Of reads the window theme once. Do NOT make colors bindings for theme changes: the app root remakes the window content when the palette changes (done in the app/workspace wave). The repo's palette is NOT `s.Palette`: keep using token roles; never introduce raw colors.
3. Visual values come from internal/design/token (sizes: `token.X.Px()`, text styles: `token.TextBody.Apply(el)` or `token.TextBody.Attr()` as a style bundle, elevation: `token.ElevationPopover.Apply(el, p)` / `.Attr(p)`). Build bundles once with `s.Of(...)` where they do not depend on per-call values.
4. Interactive looks are style states, not polling: `s.Hover(...)`, `s.Pressed(...)`, `s.Focused(...)`, `s.FocusVisible(...)`, `s.Disabled(...)`, `s.Checked(...)`, and group states (`el.Group()` + `s.GroupHover`, `s.GroupFocusWithin`) for e.g. row actions that show on row hover. `Hovered()`, `Pressed()`, `Clicked()`, `DoubleClicked()`, `Chosen()`, `Submitted()`, `Changed()` are gone: use handlers.
5. Component options that can change after mount: use a `func() T` field (nil means the zero value/static) or take a signal, and bind it (`el.Disabled(fn)`, `s.When(fn, bundle)`, `s.Background(func() s.Color {...})`). Keep plain value fields for options no caller changes over time. Before you change a public signature, grep all callers (`rg -n 'pkg\.Func\(' --type go`) and choose what serves them.
6. Model state that a view shows and handlers change becomes signals (or a store) on the model struct, made once in the constructor (so tests and other packages that build the model get them). Derived values become memos. A goroutine result is written with `c.Post`. `c.Invalidate()` is gone: set a signal instead.
7. `ui.Handle` is gone: keep a `ui.Element` (`.Ref(&el)`), call `el.Focus()` from handlers, `el.AutoFocus()` in a view. `ui.Local` is gone: make signals inside the component; clean up with `ui.OnCleanup`. `c.Key(k)` is gone: `.Key(k)` on the element, or keyed rows with `ui.For`/`ui.List`.
8. Lists: `ui.ListState` is gone. `ui.List(items, key, row)` / `ui.Tree(...)` with `.Select(sig)`, `.SelectMany(set)`, `.Expanded(set)`, `.OnActivate`, `.RowLabel`. Use the repo's design/list wrappers once they exist (read internal/design/list after its wave).
9. Measuring text: `ui.ShapeText(s, attrs, width).Width` (see token/optical.go). Reading layout (`el.Bounds()`, `Size()`) happens in handlers, bindings or effects, not in a view body.
10. Effects: `ui.Watch(compute, apply)` for side effects and for setting a signal from another; `ui.Effect` reads and acts but must not write signals. A Watch/Effect must read its signals BEFORE any early return on a plain value.
11. Tests: views run with `ui.NewTester(view, w, h)`. A test that calls t.Parallel and uses a Tester, a Recorder or signals calls `ui.TakeTurn(t)` right after. The Tester clock starts at a fixed time. Prefer asserting `len(tt.Untracked()) == 0` where a view test exists. Keep test intent; update to the new API. Do not delete tests to make them pass; if a test checked behavior that no longer exists in MyGo, replace it with the closest equivalent check and report it.
12. Remove every `// TODO(mygo 1.0)` comment in your scope once handled. At the end of your task `rg -n 'TODO\(mygo 1.0\)' <your dirs>` must print nothing.

## Project rules (from AGENTS.md and the user's rules; they are mandatory)
- Do not write code comments (no doc comments, no explanations). Exceptions: `//design:allow <reason>` for a value an outside format dictates, lint directives, and `// TECHDEBT: <limit and upgrade path>` for a deliberate shortcut.
- Build UI from internal/design components and token values; feature packages must not use raw colors, raw numbers in visual style attributes, raw MyGo widgets (ui.Button, ui.TextInput, ui.Checkbox, ...) or `c.Theme()` reads (`TestDesignRules` in internal/design checks the feature packages).
- Every interactive element keeps a label, a tooltip with its shortcut, and hover, pressed, focus-visible and disabled states. No animation (`docs/design.md` rule 8): do not add transitions; if MyGo 1.0 widgets animate by default, keep `design.Apply`'s motion-off behavior.
- Keep behavior: what the UI did before (looks, keys, focus, tooltips, menus, accessibility labels/roles) must still happen. Do not drop features to make code compile. If something truly has no 1.0 equivalent, implement the closest behavior and report it.
- Smallest clear change; no speculative abstractions; no new dependencies; keep files' responsibilities.
- zsh: quote globs in shell args.

## Working rules for agents
- Work ONLY in the directories you are given. Other agents edit other packages at the same time. Do not edit go.mod/go.sum. Do not run git commands that change state (no commit, stash, checkout, reset, restore, clean). Do not run `task check`, `task test:e2e`, the dev server, or `go test ./...` on the whole repo.
- Packages above yours (callers) are migrated later by other agents: do not edit them. If you change an exported API, write it down (see Notes).
- Check your packages: `go vet -gcflags=-e ./<pkg>/` (shows all errors), `go test ./<pkg>/`, `gofmt -l <dirs>`. Also run `go tool mygo vet` if it can target your package; if it only runs on the whole module, skip it.
- Notes: when done, write /Users/zergo0/code/editor/.mygo-migration/notes/<short-name>.md: exported API changes (old -> new signature, how callers should migrate), patterns you established that later packages should copy, behavior you could not keep and why, and anything left open. Keep it short and concrete. Later agents read these notes.
- Final message: list packages done, test results, open problems.
