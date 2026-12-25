# Blood sanity check

Run on 2026-12-25, Linux x86-64 runner with 2 CPUs and Clang 18.1.3.

- Claude Code: `2.1.358 (Claude Code)`
- Model: `claude-opus-5-6`
- Blood: `0.0.23 (#304e45c1, store vintage #ce5d0f30)`

| Step | Result | Time | First error |
|---|---|---|---|
| `claude --version` | Pass | Not measured | None |
| Install Blood 0.0.23 | Pass | 4.530 s | None |
| `blood new hello` | Pass | 0.005 s | None |
| `blood test` | Pass (1 test) | 0.795 s | None |
| `blood run` | Pass | 0.440 s | None |
| Add the `ui` package | Pass | 4.233 s | None |
| `blood check`, window with one label | Pass | 7.984 s | None |
| `blood build`, window with one label | Pass | 10.327 s | None |

The window was compiled but not opened.
