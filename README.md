# andygauge.github.io

Andrew Gauger's site: https://andygauge.github.io

Built by a small Rust static site generator (`crates/site`) and decorated by a
WebGPU fluid simulation compiled to WebAssembly (`crates/canvas`). No Ruby, no Node.

```bash
make setup                # add the wasm32-unknown-unknown target (once)
make serve                # http://localhost:4000, rebuilds on change
make build                # -> _site/
make post TITLE="Title"   # scaffold a post
make check                # what CI runs: tests, build, verify
make                      # list every target
```

Each target wraps `cargo run --release -p site -- <command>`, so plain cargo
works too. Needs a Rust toolchain with the `wasm32-unknown-unknown` target. wasm-bindgen runs in-process, so
there is no CLI to install.

## Ink quality readout

The background ink adapts to the machine (2x, 1x, 0.5x, 0.35x, then off; see
`js/paint.js`). To see and override what it is doing, open the browser console
on any page and run:

```js
inkDebug()        // show the readout, upper left: level, auto/manual, fps
inkDebug(false)   // hide it
```

Click the readout to cycle the override: auto, 2x, 1x, 0.5x, 0.35x, off, then
auto again. The readout and the override last for the tab session.

Pushes to `master` deploy through `.github/workflows/pages.yml`.

Originally forked from [{ Personal } Jekyll Theme](https://github.com/PanosSakkos/personal-jekyll-theme).
