<p align="center">
  <a href="https://instant.coffee"><img src="https://github.com/Cafekery/Coffee/raw/main/.github/header.gif" width="960" alt="Coffee: a Rust UI framework for macOS"></a>
</p>

Coffee is a Rust UI framework with no third-party dependencies. It draws with Metal on macOS and iOS, and with WebGL2 in the browser.

## Start

```sh
cargo install instant-coffee
rustup toolchain install nightly
rustup component add rustc-codegen-cranelift-preview --toolchain nightly
coffee new myapp && cd myapp
coffee dev
```

The package is `instant-coffee`. The command, and the name in your code, is `coffee`:

```rust
use coffee::*;

struct Counter {
    clicks: u32,
}

impl View for Counter {
    fn render(&mut self, _cx: &mut Cx) -> Node {
        col()
            .size_full()
            .items_center()
            .justify_center()
            .child(
                button(text(format!("Clicked {} times", self.clicks)))
                    .on_click(|this: &mut Counter, _, _| this.clicks += 1),
            )
    }
}

coffee::app!(|cx| {
    let counter = cx.new(Counter { clicks: 0 });
    cx.window(Window::new("Counter").size(800, 600), counter);
});
```

`coffee dev` patches the running app every time you save.

## Docs

- [Start here](https://github.com/Cafekery/Coffee/blob/main/.docs/README.md)
- [Guide](https://github.com/Cafekery/Coffee/blob/main/.docs/guide.md): how an app is built, and the build, drive and verify loop
- [Reference](https://github.com/Cafekery/Coffee/blob/main/.docs/reference.md): every public API and the `coffee` command
- [Recipes](https://github.com/Cafekery/Coffee/blob/main/.docs/recipes.md): working code for common screens
- [iOS](https://github.com/Cafekery/Coffee/blob/main/.docs/ios.md), [web](https://github.com/Cafekery/Coffee/blob/main/.docs/web.md) and [shipping](https://github.com/Cafekery/Coffee/blob/main/.docs/ship.md)

## Found a bug?

[Open an issue](https://github.com/Cafekery/Coffee/issues/new/choose). We don't take pull requests: a clear bug report is what helps, and we write the fix.

## License

Coffee is protected by the [Coffee License](https://github.com/Cafekery/Coffee/blob/main/LICENSE), which extends the [PolyForm Perimeter License 1.0.1](https://polyformproject.org/licenses/perimeter/1.0.1).

Made by Noah and Jace.
