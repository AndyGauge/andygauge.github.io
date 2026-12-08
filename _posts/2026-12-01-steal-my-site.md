---
layout: post
section-type: post
title: "Steal My Site: a Rust Static Site Generator and a WebGPU Ink Layer"
tags: [ '2026', 'rust', 'webgpu', 'wasm', 'static-site', 'accessibility', 'open-source' ]
description: "How this site works, and how to take it: a 23 ms Rust static site generator that fails the build on broken links and unreadable text, and a WebGPU ink simulation compiled to wasm."
---

<figure>
  <a href="/img/steal-my-site-hot-reload.webp"><img src="/img/steal-my-site-hot-reload.webp" width="1460" height="696" alt="Screen capture. On the left, an editor changes a CSS color, a canvas constant, and a Liquid template, with the make serve log below. On the right, the browser updates after each save: the button recolors without a reload, the page reloads with larger ink blooms, an error overlay appears for the broken template and disappears when it is fixed. A timer measures each change from save to visible."></a>
  <figcaption>Editing with <code>make serve</code> (click for full size). Each change, timed from save until the browser shows it: a CSS color swaps in place in 0.23 s, a change to the WebGPU canvas recompiles the wasm and reloads in 1.31 s, and a broken template shows its error over the page in 0.19 s.</figcaption>
</figure>

**TL;DR:** This site is a Jekyll-shaped folder of Markdown, YAML and Liquid. A small Rust binary builds it in about 23 ms, and a second Rust crate, compiled to WebAssembly, runs a fluid simulation on the GPU behind the page. There's no Ruby, no Node, and no CSS framework. The build fails on a broken link or unreadable text, and `make serve` reloads the browser on every save. It's MIT-licensed at [github.com/AndyGauge/andygauge.github.io](https://github.com/AndyGauge/andygauge.github.io). Here's how the pieces fit, and how to take it.

*Updated December 2 with hot reload, in-browser build errors, the ink drip, and benchmarks.*

## Why rewrite a Jekyll site

The site started in 2015 as a fork of `personal-jekyll-theme` and ran on GitHub's built-in Jekyll for ten years. When it grew a Tailwind build, publishing a blog post needed Ruby *and* Node, two toolchains I didn't otherwise use.

The rewrite kept everything a reader or a search engine sees: the same post URLs, the same folder layout, still Liquid templates. Only the machinery changed. Two crates live in one Cargo workspace, next to the content Jekyll would expect:

``` source=https://github.com/AndyGauge/andygauge.github.io/tree/53286a7a7ed645c2c8d3d70394c17f7b134a12ff
crates/site/      the generator: build, serve, bench, verify, new
crates/canvas/    the ink layer: wgpu + WGSL, compiled to wasm
_config.yml       site.* for templates
_data/*.yml       site.data.* (sections, samples, timeline, books)
_layouts/ _includes/ _posts/
css/site.css      hand-written, tokens at the top
js/               nav, hero typing, the paint.js bridge to the canvas
```

## The generator

`crates/site` is about 2,700 lines across ten modules. A `Makefile` wraps its commands:

```bash source=https://github.com/AndyGauge/andygauge.github.io/blob/53286a7a7ed645c2c8d3d70394c17f7b134a12ff/Makefile#L15-L40
make serve                # http://localhost:4000, live reload on save
make build                # -> _site/
make bench                # 20 builds, min / median / max per phase
make verify               # are linked project pages live?
make post TITLE="Title"   # scaffold a post
make check                # what CI runs: tests, build, verify
```

Each target is a thin wrapper over `cargo run --release -p site -- <command>`. Run `make` on its own to list them all.

### Loading and rendering

`content.rs` walks the tree the way Jekyll does: config, data, layouts, includes, posts, and any other file with front matter becomes a page. Underscored and dotted files, the `exclude:` list and the Rust parts stay out of the output; everything else is copied as is. Post URLs match Jekyll's `/:categories/:yyyy/:mm/:dd/:slug.html` exactly, which is what let me swap the engine without breaking a single inbound link.

Each post goes through Liquid, then Markdown, then its layout. The [`liquid`](https://crates.io/crates/liquid) crate is stricter than Jekyll: printing a missing key is an error, not an empty string. `liquid_ext.rs` adds the Jekyll filters it lacks (`markdownify`, `date_to_string`, `group_by`, `post_url` and a few more) and an `include` that takes a variable, which turns the home page into a loop over a data file:

{% raw %}
```liquid source=https://github.com/AndyGauge/andygauge.github.io/blob/150d89fcdf41da521c42c56300569f9fc17a4057/_layouts/index.html#L11-L13
{% for section in site.data.sections %}
  {% include section.include %}
{% endfor %}
```
{% endraw %}

The nav bar is built from the same `_data/sections.yml`, so a new section is one partial and three lines of YAML.

Markdown goes through [`pulldown-cmark`](https://crates.io/crates/pulldown-cmark), with kramdown-style heading ids so old `#anchor` links still land. [`syntect`](https://crates.io/crates/syntect) highlights code at build time, so the page ships no highlighting JavaScript. The generator also writes what nobody should write by hand: paginated `blog/` pages, one page per tag, the syntax stylesheet, and a QR code for every Booklog entry.

### Checks

This is the part I'd keep if I threw the rest away. The build fails when:

- **A local link points nowhere.** Every root-relative `src` and `href` in the output must resolve to a real file. The error lists each page and each broken target.
- **Data doesn't match its schema.** `_data/books.yml` is parsed strictly; a missing field or an unknown key stops the build.
- **Text is hard to read.** WCAG AA asks for 4.5:1 contrast for body text. The build reads the color tokens from `css/site.css` and checks every text color on every background, in light and dark mode, then every color in the generated syntax stylesheet against the code background.

That last check exists because dark-mode code on this site *was* hard to read, and I hadn't noticed: comments sat at 3.55:1 and light-theme colors leaked into dark mode. So the syntax colors are also fixed where they're made. Before syntect writes the stylesheet, each color that fails is moved toward white or black until it passes. Colors that already pass don't change, so the themes keep their character:

```rust source=https://github.com/AndyGauge/andygauge.github.io/blob/eedb55f84c13d2217e2d60b146a8d8b06a6d1911/crates/site/src/a11y.rs#L110-L116
pub fn legible(fg: Rgb, bg: Rgb) -> Rgb {
  if contrast(fg, bg) >= MIN_CONTRAST {
    return fg;
  }
  let target = if contrast(Rgb::WHITE, bg)
    >= contrast(Rgb::BLACK, bg)
  {
    Rgb::WHITE
  } else {
    Rgb::BLACK
  };
  (1..=100)
    .map(|i| fg.mix(target, f64::from(i) / 100.0))
    .find(|c| contrast(*c, bg) >= MIN_CONTRAST)
    .unwrap_or(target)
}
```

`verify` needs the network, so CI runs it after the build. GitHub Pages serves this site's 404 for any missing project page, so a dead `andygauge.github.io/some-project/` link still looks fine when clicked. `verify` asks the GitHub API whether the repo exists and has Pages on, then expects a 200 from the exact URL.

### Making it fast

The first version took about 280 ms per build, 340 ms with the canvas. Fine, but I wanted to know where it went, so `make bench` and `build --timings` report each phase. Every change below had to show up in those numbers *and* produce byte-identical output, or it was reverted:

{% raw %}
- **Swap the regex engine.** Oniguruma made syntect's highlighting 6× faster than `fancy-regex`.
- **Render in parallel.** Posts, pages and tag pages are independent, so they all go through [`rayon`](https://crates.io/crates/rayon).
- **Stop copying the site.** `liquid::object!` serializes what you hand it. Building each page's globals with it copied every post's HTML into every page, and turned every date back into a string, which each date filter parsed again, compiling a regex each time: about 3,700 per build. Templates now render from a struct that borrows the site.
- **Skip Liquid where there is none.** 47 of 51 posts contain no `{{` or `{%`, so they skip the parser.
- **Cache what's pure.** Highlighted code and QR codes are kept in `target/site-cache/` between builds, keyed on their input.
- **Don't ask Cargo.** Even a no-op `cargo build` costs 80 ms, so the generator checks the canvas sources' timestamps itself.
{% endraw %}

Measured as 30 alternating runs of the old and new binaries: **23 ms** for a build, down from 278 ms, and 35 ms with an empty cache. Then the question that matters: what does an *edit* cost? Every build re-renders every page, so it barely moves. One post edited, ten posts with new code blocks, or a layout edit that touches all 51 posts each came in at 23–24 ms. At that speed there's no need for dependency tracking, and no stale page it could get wrong.

### Serving

`make serve` builds once, serves `_site/` with [`tiny_http`](https://crates.io/crates/tiny_http), and watches the tree with [`notify`](https://crates.io/crates/notify). A burst of saves becomes one rebuild.

Open pages reload themselves. `serve` adds a small script to every page it serves that long-polls `/__reload`, and the poll is answered when a build finishes. A CSS-only change swaps the stylesheets in place, so the ink keeps flowing while I tune colors; anything else reloads the page. A broken template shows its error over the page, with the line and column, until a save fixes it. None of this is written into `_site/`.

## The canvas

Behind every page is a `<canvas>` running a fluid simulation. Moving the pointer stirs it, clicking drops a bloom of ink, and scrolling pushes the fluid along with the page. In the hero, each line the typing animation finishes drips a bead of ink out of the bottom of the terminal, and it runs down the page. Under the ink is a layer of green "digital rain" that the pointer uncovers for a moment before it fades back.

### The simulation

It's Jos Stam's *Stable Fluids* (1999), structured after Pavel Dobryakov's well-known WebGL fluid demo, rewritten in Rust on [`wgpu`](https://wgpu.rs) and WGSL for WebGPU only. Each step is one full-screen fragment pass. Each frame:

1. **Splat.** Queued pointer, click and scroll events add blobs of velocity, and of dye if they carry ink.
2. **Curl and vorticity.** Measure how the flow spins and push along it, so small eddies survive.
3. **Divergence, pressure, gradient.** Twenty Jacobi iterations, warm-started from 80% of last frame's pressure, then subtract the gradient to leave a flow that neither compresses nor expands. The screen edges are walls.
4. **Advect.** Carry velocity, then dye, along the flow by sampling backwards in time.
5. **Display.** Turn the dye into pixels.

Velocity and pressure run on a 128-cell grid, dye on up to 720. All of a frame's pass parameters go into one uniform buffer read through dynamic offsets, and the frame is one GPU submit.

The dye has four channels. Ink lives in `.rgb`. The `.a` channel is the reveal mask: the pointer paints it, the fluid carries it like any other dye, and it fades about four times faster than the ink. The display pass draws the rain only where the mask is:

```wgsl source=https://github.com/AndyGauge/andygauge.github.io/blob/150d89fcdf41da521c42c56300569f9fc17a4057/crates/canvas/src/fluid.wgsl#L192-L196
let reveal = smoothstep(0.0, 1.0, clamp(here.a, 0.0, 1.0));
var rain = vec2<f32>(0.0);
if (reveal > 0.004) {
  rain = matrix(in.uv * p.res) * reveal;
}
```

### Paper and night

Light and dark mode aren't a color swap here. They're two different physical models.

In light mode the dye is pigment on paper. Each splat stores *absorbance*, how much light the ink soaks up, and the display pass applies Beer–Lambert, `paper * exp(-absorb)`, with extra absorbance where the dye changes quickly. That darkens the edges of each pool, the way watercolor dries. In dark mode the dye is light, added over `#0d1117` with a soft blur so it glows. The rain follows the same rule: green ink on paper, glowing glyphs at night.

### The bridge

The Rust side exports one `Painter` through `wasm-bindgen`: `pointer_move`, `drop_ink`, `drip`, `scroll`, `resize`, `set_dark` and `frame`. `js/paint.js` is under 90 lines. It loads the module, forwards DOM events, and calls `frame` from `requestAnimationFrame`. Other scripts ask for ink without importing anything:

```js source=https://github.com/AndyGauge/andygauge.github.io/blob/a87a3acb1f442fd24f16d30ab85caa6662cb559c/js/paint.js#L53-L54
// a bloom
window.dispatchEvent(new CustomEvent("ink", { detail: { x, y } }));
// a bead that runs down
window.dispatchEvent(new CustomEvent("drip", { detail: { x, y } }));
```

The drip starts *below* the terminal box, not at the cursor. The box has a backdrop blur, so ink under it was invisible, and for a while nothing seemed to happen at all.

Without WebGPU, or with reduced motion requested, none of this runs and the page keeps a CSS gradient. The canvas is `aria-hidden` and purely decorative.

The generator builds the canvas itself: `cargo build -p canvas --target wasm32-unknown-unknown`, then `wasm-bindgen` as a library (`wasm-bindgen-cli-support`) into `_site/pkg/`. There's nothing extra to install. The one rule: `wasm-bindgen` is pinned with `=` in both crates' `Cargo.toml`, and the two must match.

## How it fits together

The canvas sits under the page, so everything on top has to stay readable while ink moves behind it. Surfaces are translucent with a backdrop blur, and prose always sits on a card. Colors are tokens on `:root`, each a `light-dark()` pair, which is also the shape the contrast check reads:

```css source=https://github.com/AndyGauge/andygauge.github.io/blob/eedb55f84c13d2217e2d60b146a8d8b06a6d1911/css/site.css#L17-L55
:root {
  --bg: light-dark(#ffffff, #0d1117);
  --text: light-dark(#24292f, #e6edf3);
  --surface: light-dark(rgb(255 255 255 / 0.82),
                        rgb(13 17 23 / 0.72));
  color-scheme: light dark;
}
:root[data-theme="dark"] { color-scheme: dark; }
```

The toggle next to the site name sets `data-theme` on `<html>`. Every token follows it, so does the syntax stylesheet, and a `themechange` event tells the canvas to switch between paper and night. With no choice saved, the site follows your system. An inline script in `<head>` applies a saved choice before first paint, so a page never flashes the wrong mode.

Deploying is one GitHub Actions workflow: test, build, `verify`, upload `_site/` to Pages.

## How it got here

Each step is a PR, if you'd rather read diffs than prose:

- [#31 Rewrite in Rust](https://github.com/AndyGauge/andygauge.github.io/pull/31): the generator and the canvas replace Jekyll and Tailwind. 168 files, about 7,300 lines in and 5,250 out, mostly the Tailwind build and stub files.
- [#32 Accessibility verification](https://github.com/AndyGauge/andygauge.github.io/pull/32): the contrast check, legible syntax colors, `light-dark()` tokens, and the theme toggle.
- [#33 Steal this site](https://github.com/AndyGauge/andygauge.github.io/pull/33): this post and the `Makefile`.
- [#34 Make the site build 14× faster](https://github.com/AndyGauge/andygauge.github.io/pull/34): the optimizations above, with the benchmark script and before/after numbers, plus hot reload, the error overlay and the drip.

## Steal it

It's MIT-licensed. To make it yours:

1. **Fork or copy the repo.** For a user site, name it `<you>.github.io`.
2. **Set Pages to use Actions.** In Settings → Pages, set the source to "GitHub Actions". `.github/workflows/pages.yml` does the rest on every push to `master`.
3. **Install the wasm target:** `make setup`.
4. **Replace my content:**
   - `_config.yml`: title, description, url, email, social links.
   - `_data/sections.yml`: which home sections appear, in what order.
   - `_data/samples.yml`, `timeline.yml`, `books.yml`: your work, your history, your reading.
   - `_includes/intro.html`, `faq.html`, `contact.html`: the copy.
   - `js/code-generator.js`: the snippets the hero types.
   - `_posts/`: delete mine, then `make post TITLE="Hello"`.
5. **Run it:** `make serve` and open `localhost:4000`.

To restyle, edit the tokens at the top of `css/site.css`; the contrast check tells you if a new color is too faint, in either mode. To change the ink, the tuning constants are at the top of `crates/canvas/src/lib.rs`: grid sizes, fade rates, swirl, the matrix cell size, how often an idle page drops ink, and the palette.

If you only want one piece, take it. `crates/canvas` knows nothing about the site, just a canvas element and some events, so it drops into any page that can load wasm. And the contrast check in `crates/site/src/a11y.rs` is under 300 lines, needing only `regex` and `anyhow`. It's worth copying into any site with a dark mode.
