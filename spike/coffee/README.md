# Coffee editor spike

A test, not a port: can [Coffee](https://instant.coffee) carry the main editor view of this app with our own editor component?

Made with Coffee: https://instant.coffee

## Run

Needs macOS on Apple Silicon and rustup. `rust-toolchain.toml` selects the compiler.

```sh
cargo run --release -- <folder> [file]
cargo test
```

Measure with `python3 bench/measure.py <build|bundle|checks|screenshots|latency|launch|go|table>`. Run `build` and `bundle` first. Results go to `out/`. The workflow `.github/workflows/coffee-spike.yml` runs all of them.

`checks` uses the clipboard.

## Layout

- `text/`: text model, cursors, undo, Go highlighting, files. No UI code; its tests run on Linux.
- `app/`: the window, our editor component, and the benchmarks that drive the real app.
- `bench/`: builds, launches, and measures the app from outside.
- `vendor/coffee/`: the pinned copy of Coffee.

## Pinned versions

| Part | Version |
| --- | --- |
| Rust | 1.101.0 |
| Coffee | 0.1.2, commit `c2c6921cd00d55f15f68b827ca121aa326b1f558` |
| ropey | 1.6.1 |
| unicode-segmentation | 1.14.0 |

`Cargo.lock` pins the two crates that ropey needs: smallvec and str_indices.

## Changes to Coffee

224 lines added, 17 removed. The license and notices of Coffee are in `vendor/coffee/`, unchanged.

| File in `vendor/coffee/` | Lines | Change |
| --- | --- | --- |
| `Cargo.toml` | +0 -8 | The workspace holds only the two crates we copied. |
| `crates/coffee/src/app.rs` | +5 -0 | Text input goes to the text client when one is set. |
| `crates/coffee/src/canvas.rs` | +7 -2 | `Canvas::text_in` draws text in a given font. `Canvas::text` calls it. |
| `crates/coffee/src/gpu/mod.rs` | +23 -0 | `last_frame_done` and `frame_in_flight` report finished frames, for the measurements. |
| `crates/coffee/src/lib.rs` | +2 -0 | Exports for the new functions and the `TextClient` trait. |
| `crates/coffee/src/platform/mod.rs` | +2 -0 | Declares the new module. |
| `crates/coffee/src/platform/textclient.rs` | +143 -0 | New: the `TextClient` trait, `Cx::set_text_client`, and `Cx::end_composition`. A custom view can be the target of input methods. |
| `crates/coffee/src/platform/textinput.rs` | +42 -7 | The macOS text input functions ask the text client first. |

Not copied: `coffee-update`, `coffee-settings`, the examples, the website, the scripts, and the link `crates/coffee/docs`, whose target is not in the copy.

## Known limits

- Go colors come from our own lexer. It does not parse, so it guesses types and calls from the text around a name.
- VoiceOver gets the name of the editor but not its text.
- Only UTF-8 files open.
- The app does not notice when another program changes an open file.
- Very long lines that are not ASCII are drawn in full.
