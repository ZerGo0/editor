# wave9 gitui diffs (part 2): NOT STARTED, analysis only

No file was edited. All files in scope are still in the state left by `migrate-ui -write` (gofmt unaffected). Package does not build yet: other parts are open too.

## Fully migrated
None.

## Partly migrated
None.

## Not started (all of the scope)
diffview.go diffload.go(no change needed, no UI) diffnav.go diffscroll.go diffoptions.go hunkactions.go hunkpatch.go(no UI, no change) gutter.go linechange.go blame.go blamestatus.go editortitle.go editorcommands.go selectedranges.go compare.go revisionfile.go openfile.go patchtab.go grouptab.go review.go conflicts.go merge.go mergemodel.go(no UI) rebase.go rebasemodel.go(no UI) savefiles.go(no UI) discard.go(no UI), and the tests diffview_test diffscroll_test diffnav_test diffmodes_test editorgit_test.
Known TODO(mygo 1.0) comments are in: merge.go, diffoptions.go, diffview.go, hunkactions.go, conflicts.go, diffscroll.go, revisionfile.go, rebase.go, linechange.go, grouptab.go.

## Findings and plan (decisions not yet applied)
- Callers outside my files that need edits: skeleton.go (patchTab.skeleton calls t.placeholder.Render(t.options()); mergeTool.skeleton calls placeholder.toolbar()/panes(); todoSkeleton uses todoRow/todoRowContent with &choice), persist.go (viewLayout.MergeSplit/ResultSplit/DiffSplit are plain floats; plan: signals local to mergeTool/diffTab initialised from g.layout and written back with ui.Watch), overlay.go (calls changePopup, rebaseDialog, conflictsDialog; these must become mounted once, using ui.Show on a signal).
- Model state to turn into signals: diffTab (loading, err, state/engine/media shown, layout *ui.Signal[int] for action.Segmented, focused), patchTab (loading, loaded, err, items), changeState (open, index), conflictsState (use listState; focusList), rebaseState (open, loading, err, items, actions per row, selected, messages), mergeTool (model version/chunks, current, loading, err), diffOptions (inline, expandAll, hideNumbers as signals; menu items read them), blameOptions.
- Diff mount: use ui.DynamicOn(eng.Texts, ...) around editor.DiffView(d) (see wave4-diffmode); layout change needs a remount (DynamicOn keyed on layout). Fields set after mount need d.Refresh(). Engine: eng.Follow() once in the view; Install(func(a editor.DiffAnnotation)); Controls API: diffmode.Session.Whitespace/ShowMoves are signals, pass them to action.Select/Checkbox directly. Segmented takes *ui.Signal[int].
- Old side scrollbar (diffscroll.go): MyGo 1.0 DiffView sets noScrollbar on the old side in split layout, so keep the custom overlay. Replace HandleInput with OnPointer/OnPointerMove on the absolute box; wrap hover with wrap.OnHover(signal); repaint with d.OnView = func(){ bar.Repaint() }. diffscroll_test reads tab.bar.bar and tab.localBar(): keep those names.
- SplitPercent drag: DiffState.SplitPercent is a plain field set by the divider; there is no callback. Persist it from d.OnView or read it in a handler when the tab closes/unmounts (open problem).
- multidiff (patchtab.go): follow wave8-multidiff notes: Render(o), Options.Busy func() bool, Toolbar func(), Entry.Frame -> Entry.Mount with ui.Watch, Entry.Actions/Section func(). Layout()/Tree() are tracked reads; persist with ui.Watch instead of before/after reads in render().
- changePopup (linechange.go): ui.Overlay + .Modal(); use ui.Show(open) and OnPressOutside; DiffView needs a remount per hunk (key on index).
- Blame: BlameStatusItem and decorateBlame read caret/buffer state per frame; need a Watch over st.CursorPos/Buffer.Version signals, check editor.State for tracked reads (not verified).
- merge.go arrows: positions depend on st.ScrollY()/LineTop: needs repaint/relayout on scroll (use State.OnView-like hook if exists; not verified). ui.SplitPercent takes *ui.Signal[float32]; SplitReset becomes the split's .Reset before Style.
- rebase.go: ui.List(items, key, row) with Select signal; Alt+Up/Down via OnShortcut on the list; per-row action signal; reword field with field.TextArea on a signal.
- Tests: diffmodes_test useSession must use diffmode.Session.Get/Set; replace diffmode.Session.Whitespace = x with .Whitespace.Set(x); g.snap.status / g.settings.* reads in editorgit_test and diffmodes_test need Peek()/status(); add ui.TakeTurn(t) after t.Parallel() in tests that use signals.

## Open problems
- Everything above. Next agent should start with diffview.go/diffscroll.go (core of the part), then patchtab.go, then dialogs (conflicts, rebase, linechange), then merge.go, then blame, then tests.
