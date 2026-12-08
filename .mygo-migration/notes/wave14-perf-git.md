# Wave 14: perf, git scenarios (internal/gitui, internal/multidiff, internal/git)

## Numbers (baseline 51df2d3 / after migration / now)
- open Source Control with 10k changes: idle 0 / 1 / 1 (caret blink); peak 189.3 MiB (budget 182) / fixed: 3 of 3 runs under 182; settled 63 ms / 58 ms / 57-59 ms.
- open Source Control (200k commits): idle 0 / 1 / 1 (caret blink); peak 148.8-149.3 (measured by me at baseline) / 151.9 / 150.7-151.7 (budget 150).
- scroll the Graph (200k commits): idle 0 / 1 / 1 (caret blink); peak under 153 / 154.0 / 153.9-154.4.
- open Source Control with 500+ changes: idle 1 / 2 / 1 (caret blink).
- open the Graph (200k commits): p95 103 ms (baseline, n=2 noise) / 53 ms / 53 ms. No flag now (5 runs, 52-54 ms).

## Idle frames: not a timer, it is the caret blink of the commit message
- Every remaining idle frame is a frame drawn at 530 ms steps that redraws only the Commit Message field (e.g. "redrew 206x22 at 24,104", 0 bindings, 22 painted). "Show Source Control" focuses the commit message (workspace FocusSideView -> FocusCommitMessage), as at 51df2d3 (checked by a println in a copy of the baseline).
- At 0.10 the blink drew no logged frame (a copy of the baseline prints no frame line at all in the idle window), so the baseline counted 0. In 1.0 each blink is a frame line (wave13-e2e-perf: "every drawn frame is a frame").
- MyGo blinks 30 s after focus or key (ui/caret.go); no app code or option can stop it. The harness rule allows the blink only for actions that declare IdleFrames: blinkFramesPerSec. The Git actions (openSourceControlAction in qa_actions_test.go, scrollGraphAction in qa_stress_test.go, "Prepare" with Show Source Control) do not declare it. I did not change scenarios or focus behavior. Fix on the harness side: set IdleFrames: blinkFramesPerSec on those latencyActions; or decide the product should not focus the commit message on "Show Source Control".
- No timers, After loops, skeletons or spinners draw after load in gitui (checked the frame logs of all four scenarios: only the blink frames are idle).

## Memory
Root cause of the 10k flag: the changes list entries were rebuilt for every read. changeEntries (flattenChanges + changeGroups over 10k rows) ran about 6 times per open (noChanges, the List binding, handlers), and Status.Staged() copied the 10k files for each count in hasChangesToCommit, statusLabel, commit flow.
- internal/gitui/scm.go: changeEntries caches its result by (status pointer, tree, sort, closed map); signals are still read before the check so bindings keep following them.
- internal/git/status.go: CountStaged/CountUnstaged/CountUntracked/CountConflicted (no copy); filter allocates exactly. Callers in gitui (scmcommit.go, stash.go, statusbar.go, commitflow.go) use them.
- internal/gitui/scmmodel.go: changeGroups and flattenChanges reserve their slices (slices.Grow).
- internal/gitui/scmgraph.go: graph pages are joined with slices.Concat (was Clone + append, two copies); graphPills returns early for commits without refs (no map per commit).
The 200k flags (150.7-151.7 vs 150; 153.9-154.4 vs 153) are not gitui: the allocation during the action is about 11 MiB in total (pprof diff before/after, alloc_space; gitui+git about 3 MiB), the live Go heap is about 23 MiB, and a forced GC does not lower the footprint. The footprint is the same 141 MiB at the start as at baseline, but the baseline footprint falls to 81-90 MiB some seconds after the action (my measure: prepare 142.9, peak 146.4, later 90 then 81.5); the current app stays at the peak (141.6 -> 151.5 -> 151.4 after 5 s). So the engine or app keeps about 50 MiB that the baseline released. Leads for the owners of startup memory:
- resources.registerFonts (resources/resources.go) reads 4 embedded fonts of 3.3 MB with fs.ReadFile (embed.FS.ReadFile copies): 13 MB in use, 55% of the live Go heap. MyGo 1.0 ui.RegisterFont keeps the data. A //go:embed into []byte per font avoids the heap copy.
- command.(*Command).Label allocates 4 MB at registry Add (startup); regexp compile at startup 4-7 MB (alloc).

## Runtime warnings
- gutter.go:66 and gitui.go:199 (reads of baseRev, phase, snap from Git.Base): Git.Base is now the tracked read (baseRev, phase, snap Get, then PeekBase). New PeekBase(path) reads inside ui.Untrack and is for callers outside a binding. internal/workspace/git.go applyDiffBase (called from the editor tab view body and Watch applies) now calls PeekBase; diffBases (the Watch compute) keeps Base. Checked: no "mygo:" warning from gitui in the e2e app output of the 5k-line, 210-file and 10k-file stacked diff scenarios.
- multidiff/selection.go:64 (Set in a view body): selectionBar no longer publishes at mount; it resets the track with ui.OnCleanup(t.done) on unmount.
- Not mine, still logged: internal/workspace/wordwrap.go:9 (reads a signal outside a binding), seen in the 10k stacked diff scenario.

## Tests
New: TestChangeEntriesAreBuiltAgainOnlyWhenTheirInputsChange (gitui), counts check in the git status test. go test of internal/git, internal/gitui, internal/multidiff, internal/design pass; go vet -gcflags=-e, go tool mygo vet ., gofmt clean; e2e of Git/Source Control/stacked diff/conflicts/commit tests pass.
