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

Pushes to `master` deploy through `.github/workflows/pages.yml`.

Originally forked from [{ Personal } Jekyll Theme](https://github.com/PanosSakkos/personal-jekyll-theme).
