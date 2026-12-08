# wave13: e2e GitHub tests

## Results
- TestGitHubViews, TestGitHubPullRequestPaging, TestGitHubLargePullRequest: pass.
- TestViewRedlines: github-pull-requests, github-issues, github-pr-detail, github-issue-detail open now (no view-unreachable). Redline findings (padding top, Changed Files align) remain for the redline agent.
- Stress scenarios (EDITOR_E2E_PERF=1, TestInputLatencyBudget/scenarios/...): scroll-the-pull-request-list-(1000-PRs), scroll-the-issue-list-(1000-issues), scroll the notification list, open-a-pull-request-with-300-changed-files each pass alone (3 runs of the open scenario, 1 or more of the others). The same scenarios run in parallel on a loaded machine can still hit the 10 s "#1000 by" wait.

## Root causes
1. Row not found: the side list rows of prui and issueui (list.View with Tree: true) were exported as treeItem only; the tests (as at 51df2d3) wait for listItem. The shared fix is in internal/design/list/view.go (another agent: flatTreeItem now applies to the element Row returns, so the outer row is listItem and an inner node is treeItem). No change was needed in prui, issueui or ghshared.
2. Stress "#1000 by" not loaded (test harness, not product): with a search both the Search Results section and My Issues have "Load more". In 1.0 the list keeps the pressed "Load more" row in view, so loadAllRows presses the search section first (29 presses) and then My Issues, and the cap of 40 stopped before it was done. Old behavior scrolled to the last section and finished after 31 presses. stressGitHubLoadMoreMax is 80 now (the loop still ends when no "Load more" is left).
3. Latency flags (230 ms input to last frame, 1 idle frame) on the PR and issue list scrolls: the search field kept focus after loadAllRows (Act "press" no longer moves focus), so its caret blink drew a frame. Prepare now focuses the list before it scrolls to the top.
4. open-a-pull-request-with-300-changed-files: after the first open and "Close Editor" the PR row was remade (a retained row remakes when its value changes), so the node id kept from Prepare was gone ("no element 202"). Reset now finds the row again.

## Files changed
- e2e/qa_stress_github_test.go (cap 80, FocusNode(list) in scrollGitHubListAction, openLargePullRequestAction finds the row again in Reset).

## Open
- Flat Tree rows now have two nodes (listItem outer, treeItem inner with a different label); unit tests that look for ui.RoleTreeItem by name were not rechecked.
- Row nodes of the side lists are remade after a detail opens: callers that keep node ids must find the row again.
