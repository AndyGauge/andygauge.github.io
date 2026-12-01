# andygauge.github.io

Andrew Gauger's site: https://andygauge.github.io

Built by a small Rust static site generator (`crates/site`) and decorated by a
WebGPU fluid simulation compiled to WebAssembly (`crates/canvas`). No Ruby, no Node.

```bash
cargo run --release -p site -- serve          # http://localhost:4000, rebuilds on change
cargo run --release -p site -- build          # -> _site/
cargo run --release -p site -- new "Title"    # scaffold a post
```

Needs a Rust toolchain with the `wasm32-unknown-unknown` target
(`rustup target add wasm32-unknown-unknown`). wasm-bindgen runs in-process, so
there is no CLI to install.

Pushes to `master` deploy through `.github/workflows/pages.yml`.

Originally forked from [{ Personal } Jekyll Theme](https://github.com/PanosSakkos/personal-jekyll-theme).
