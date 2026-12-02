---
layout: post
section-type: post
title: "Steal My Site: a Rust Static Site Generator and a WebGPU Ink Layer"
tags: [ '2026', 'rust', 'webgpu', 'wasm', 'static-site', 'accessibility', 'open-source' ]
---

**TL;DR:** This site is a Jekyll-shaped folder of Markdown, YAML and Liquid templates. A small Rust binary builds it, and a second Rust crate, compiled to WebAssembly, runs a fluid simulation on the GPU behind the page. There's no Ruby, no Node, and no CSS framework: one `make serve` builds everything, serves it locally, and fails the build on a broken link or unreadable text. It's MIT-licensed at [github.com/AndyGauge/andygauge.github.io](https://github.com/AndyGauge/andygauge.github.io). This post explains how the pieces fit, and how to take it for your own site.

## Why rewrite a Jekyll site

The site started in 2015 as a fork of `personal-jekyll-theme`. For ten years it ran on GitHub's built-in Jekyll. Later it also needed a Tailwind build, which meant Node, which meant two toolchains I didn't otherwise use, just to publish a blog post.

The rewrite kept everything a reader or a search engine would see. Post URLs are the same, the folder layout is the same, and the templates are still Liquid. Only the machinery underneath changed. It came out to 168 files changed, about 7,300 lines in and 5,250 out, most of the removals being the Tailwind build and stub files the old setup needed.

What's left is two crates in one Cargo workspace:

```
crates/
├── site/     the generator: build, serve, verify, new
└── canvas/   the ink layer: wgpu + WGSL, compiled to wasm
```

Plus the content, in the same tree Jekyll would expect:

```
_config.yml       site.* for templates
_data/*.yml       site.data.* (sections, samples, timeline, books)
_layouts/         page shells
_includes/        partials
_posts/           YYYY-MM-DD-slug.md
css/site.css      hand-written, tokens at the top
js/               nav, hero typing, the paint.js bridge to the canvas
```

## The generator

`crates/site` is about 2,000 lines across nine modules. It has four commands: `serve`, `build`, `verify` and `new`. A `Makefile` wraps them:

```bash
make serve                # http://localhost:4000, rebuilds and reloads on save
make build                # -> _site/
make verify               # are linked project pages live?
make post TITLE="Title"   # scaffold a post
make check                # what CI runs: tests, build, verify
make                      # list every target
```

Each target is a thin wrapper over `cargo run --release -p site -- <command>`, so plain cargo works too. `serve-fast` and `build-fast` skip compiling the canvas when you're only touching content.

### Loading

`content.rs` walks the tree the way Jekyll does. It reads `_config.yml`, every file in `_data/`, the layouts, the includes, and the posts. Any other file with YAML front matter is a page. Anything starting with `_` or `.`, the `exclude:` list, and the Rust parts (`crates/`, `target/`, `Cargo.*`) stay out of the output. Everything else is copied as is.

Post URLs match Jekyll's `/:categories/:yyyy/:mm/:dd/:slug.html` exactly. That one rule is what let me swap the engine without breaking a single inbound link.

### Rendering

Each post goes through Liquid first, then Markdown, then its layout. The [`liquid`](https://crates.io/crates/liquid) crate handles templates. It's stricter than Jekyll: printing a missing key is an error rather than an empty string. Optional fields have to be guarded with an `if` before they're printed.

Jekyll ships some filters the crate doesn't, so `liquid_ext.rs` adds them: `markdownify`, `xml_escape`, `date_to_string`, `date_to_xmlschema`, `group_by`, `post_url`. It also adds an `include` that accepts a variable. That makes the home page a loop over a data file:

{% raw %}
```liquid
{% for section in site.data.sections %}
  {% include section.include %}
{% endfor %}
```
{% endraw %}

`_data/sections.yml` lists the sections in order, and the nav bar is built from the same list. To add a section, you write a partial and add three lines of YAML.

Markdown goes through [`pulldown-cmark`](https://crates.io/crates/pulldown-cmark) with smart quotes and tables, and heading ids that match kramdown's, so old `#anchor` links still land. Code blocks are highlighted at build time by [`syntect`](https://crates.io/crates/syntect) into classed spans, so the page ships no highlighting JavaScript.

The generator also produces some things nobody has to write by hand: paginated `blog/` pages, one page per tag (no stub files), the syntax stylesheet, and a QR code for every Booklog entry.

### Checks

This is the part I'd keep even if I threw the rest away. The build fails when:

- **A local link points nowhere.** After rendering, every root-relative `src` and `href` (one that starts with `/`) must resolve to a real file in the output. The error lists each page and each broken target.
- **Data doesn't match its schema.** `_data/books.yml` is parsed strictly. A missing field or an unknown key stops the build.
- **Text is hard to read.** WCAG AA asks for a contrast ratio of at least 4.5:1 for body text. The build reads the color tokens from `css/site.css` and checks every text color against every background, in both light and dark mode. Then it checks every color in the generated syntax stylesheet against the code-block background. This check exists because dark-mode code on this site was hard to read and I didn't notice. Comments were at 3.55:1, and the light theme's colors were leaking into dark mode.

The syntax colors are also fixed where they're made. Before syntect writes the stylesheet, each theme color is moved toward white or black, a step at a time, until it reaches 4.5:1 on the real code background. Colors that already pass don't change, so the themes keep their character:

```rust
pub fn legible(fg: Rgb, bg: Rgb) -> Rgb {
    if contrast(fg, bg) >= MIN_CONTRAST {
        return fg;
    }
    let target = if contrast(Rgb::WHITE, bg) >= contrast(Rgb::BLACK, bg) { Rgb::WHITE } else { Rgb::BLACK };
    (1..=100).map(|i| fg.mix(target, f64::from(i) / 100.0)).find(|c| contrast(*c, bg) >= MIN_CONTRAST).unwrap_or(target)
}
```

`verify` is a separate check that needs the network, so CI runs it after the build. GitHub Pages serves this site's 404 page for any missing project page, so a link to `andygauge.github.io/some-project/` looks fine when you click it even if that project's Pages site is gone. `verify` asks the GitHub API whether each linked repo exists and has Pages turned on, then requests the exact URL and expects a 200.

### Making it fast

The first version of the generator took about 290 ms per build. That's fine, but I wanted to know where it went, so the generator has a benchmark built in. `make bench` builds the site 20 times and prints the min, median and max of each phase. Each optimization below had to show up in those numbers and produce byte-identical output, or it was reverted:

{% raw %}
- **Swap the regex engine.** syntect can use `fancy-regex` or Oniguruma. Oniguruma made highlighting 6× faster.
- **Render in parallel.** Posts, pages and tag pages are independent, so they all go through [`rayon`](https://crates.io/crates/rayon).
- **Stop copying the whole site.** `liquid::object!` serializes whatever you hand it. Building each page's globals with it copied every post's HTML for every page, *and* turned every post's date back into a string. Then each `date_to_string` parsed that string again, and liquid compiles a regex for every parse: about 3,700 regex compilations per build. Templates now render from a struct that borrows the site.
- **Skip Liquid where there is none.** 47 of 51 posts contain no `{{` or `{%`, but the parser still scanned every byte of them.
- **Memoize what's pure.** Highlighted code blocks and QR codes are cached between builds in `target/site-cache/`. Compiling syntect's grammars was the largest one-time cost, and Oniguruma compiles one regex at a time, so it couldn't be parallelized away.
- **Don't ask Cargo when nothing changed.** Even a no-op `cargo build` costs 80 ms. The generator now checks the canvas sources' timestamps itself.
{% endraw %}

The result is 20 ms for a full build, about 14× faster. With an empty cache it's about 30 ms.

### Serving

`make serve` builds once, starts a small [`tiny_http`](https://crates.io/crates/tiny_http) server, and watches the tree with [`notify`](https://crates.io/crates/notify). A burst of saves settles for 150 ms and becomes one rebuild. A full build of 51 posts takes about 20 ms, so the page is rebuilt before I've switched windows. Open pages reload themselves: `serve` adds a small script to every page it serves that long-polls `/__reload`, and the request is answered when a build finishes. A CSS-only change swaps the stylesheets in place, so the ink keeps flowing while I tune colors. A broken template shows its error in an overlay on the page, pointing at the line and column, until the next save fixes it. The script is only added by `serve`, never written into `_site/`. The canvas is only recompiled when something under `crates/canvas/` changes.

## The canvas

Behind every page is a `<canvas>` running a fluid simulation. Moving the pointer stirs it and leaves a trail. Clicking drops a bloom of ink. Scrolling pushes the fluid along with the page. In the hero, each line the code-typing animation finishes drips ink at the cursor. Under the ink there's a layer of green "digital rain". The pointer uncovers it for a moment, and then it fades back.

### The simulation

It's Jos Stam's *Stable Fluids* (1999), following the structure of Pavel Dobryakov's well-known WebGL fluid demo. I rewrote it in Rust on [`wgpu`](https://wgpu.rs) and WGSL, targeting WebGPU only. Every step is one full-screen fragment pass that reads one or two textures and writes another. Each frame:

1. **Splat.** Queued pointer, click and scroll events add Gaussian blobs of velocity, and of dye if the event carries ink.
2. **Curl, then vorticity.** Measure how much the flow spins and push along it, so small eddies survive instead of smearing out.
3. **Divergence.** Measure where fluid is piling up or thinning out. The screen edges act as walls.
4. **Pressure.** Twenty Jacobi iterations, starting from 80% of last frame's pressure.
5. **Gradient.** Subtract the pressure gradient, which leaves a velocity field that neither compresses nor expands.
6. **Advect.** Carry velocity, then dye, along the flow by sampling backwards in time.
7. **Display.** Turn the dye into pixels.

Velocity and pressure run on a 128-cell grid (measured on the screen's short side). Dye runs up to 720. Fields that are read and written in the same step live in ping-pong pairs that swap after each pass. All the pass parameters for a frame are written into a single uniform buffer, each pass reads its own slot through a dynamic offset, and the whole frame goes to the GPU as one submit.

The dye texture has four channels. The ink lives in `.rgb`. The `.a` channel is the reveal mask: the pointer paints it, the fluid carries it along like any other dye, and it fades about four times faster than the ink. The display pass draws the rain everywhere, then shows it only where the mask is:

```wgsl
let reveal = smoothstep(0.0, 1.0, clamp(here.a, 0.0, 1.0));
var rain = vec2<f32>(0.0);
if (reveal > 0.004) {
    rain = matrix(in.uv * p.res) * reveal;
}
```

### Paper and night

Light and dark mode aren't a color swap here. They use two different physical models.

In light mode the dye is pigment on white paper. Each splat stores *absorbance*, meaning how much light the ink soaks up. The display pass applies Beer–Lambert, `paper * exp(-absorb)`, and adds extra absorbance where the dye changes quickly. That darkens the edges of each pool, the way watercolor dries.

In dark mode the dye is light. It's added over the page color, `#0d1117`, with a soft blur so it glows.

The rain follows the same rule. In light mode it's green ink, using the absorbance of the site's `--success` green. In dark mode the glyphs emit light.

### The bridge

The Rust side exports a single `Painter` through `wasm-bindgen`. Its methods are `pointer_move`, `drop_ink`, `scroll`, `resize`, `set_dark`, and `frame`. `js/paint.js` is under 90 lines: it loads the module, forwards DOM events, and calls `frame` from `requestAnimationFrame`. Other scripts can request ink without importing anything, by dispatching an event:

```js
window.dispatchEvent(new CustomEvent("ink", { detail: { x, y } }));
```

It does nothing if the browser has no WebGPU or the visitor asked for reduced motion. In that case the page keeps a CSS gradient behind it. The canvas is `aria-hidden` and purely decorative.

### How the build wires it in

The generator builds the canvas itself. It runs `cargo build -p canvas --target wasm32-unknown-unknown`, then calls `wasm-bindgen` as a library (`wasm-bindgen-cli-support`) rather than a CLI, and writes the output to `_site/pkg/`. Nothing extra to install. The one rule: the `wasm-bindgen` version is pinned with `=` in both crates' `Cargo.toml` files, and the two must match.

## How it fits together

The canvas sits under the page, so everything on top has to stay readable while ink moves behind it. The stylesheet handles that with translucent surfaces and a backdrop blur. Prose always sits on a card. Colors are tokens on `:root`, each one a `light-dark()` pair:

```css
:root {
  --bg: light-dark(#ffffff, #0d1117);
  --text: light-dark(#24292f, #e6edf3);
  --surface: light-dark(rgb(255 255 255 / 0.82), rgb(13 17 23 / 0.72));
  color-scheme: light dark;
}
:root[data-theme="dark"] { color-scheme: dark; }
```

The toggle next to the site name in the top bar sets `data-theme` on `<html>`. Every token follows it, and so does the generated syntax stylesheet. It also fires a `themechange` event, and `paint.js` passes that on to `set_dark`, so the canvas switches between paper and night. Choose nothing and the site follows your system setting. A small inline script in `<head>` applies a saved choice before first paint, so a page never flashes the wrong mode.

Deploying is one GitHub Actions workflow. It runs the tests, builds, runs `verify`, and uploads `_site/` to Pages.

## Steal it

It's MIT-licensed. Here's how to make it yours:

1. **Fork or copy the repo.** For a user site, name it `<you>.github.io`.
2. **Set Pages to use Actions.** In Settings → Pages, set the source to "GitHub Actions". The workflow in `.github/workflows/pages.yml` does the rest on every push to `master`.
3. **Install the wasm target:** `make setup`, which runs `rustup target add wasm32-unknown-unknown`.
4. **Make it yours:**
   - `_config.yml`: title, description, url, email, social links.
   - `_data/sections.yml`: which home sections appear, in what order. Delete the ones you don't want.
   - `_data/samples.yml`, `_data/timeline.yml`, `_data/books.yml`: your work, your history, your reading.
   - `_includes/intro.html`, `faq.html`, `contact.html`: the copy.
   - `js/code-generator.js`: the snippets the hero types.
   - `_posts/`: delete mine, then `make post TITLE="Hello"`.
5. **Run it:** `make serve` and open `localhost:4000`. `make` on its own lists the other targets, and `make check` runs what CI runs.

To restyle it, edit the tokens at the top of `css/site.css`. The contrast check will tell you if a new color is too faint, in either mode. To change the ink, the tuning constants are at the top of `crates/canvas/src/lib.rs`: grid sizes, how fast ink and the rain fade, swirl strength, the matrix cell size, how often an idle page drops ink on its own, and the palette.

If you only want one piece, take it. `crates/canvas` doesn't know about the site, just a canvas element and some events, so it drops into any page that can load a wasm module. And the contrast check in `crates/site/src/a11y.rs` is about 300 lines with no dependencies beyond `regex` and `anyhow`, worth a copy for any site that has dark mode.
