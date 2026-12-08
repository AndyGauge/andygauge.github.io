# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

Andrew Gauger's personal site at https://andygauge.github.io. It's built by a site-specific Rust static site generator (`crates/site`) that reads a Jekyll-shaped tree and renders it with the `liquid` crate. A WebGPU fluid simulation compiled to wasm (`crates/canvas`) paints the background. There's no Ruby, no Node, and no Tailwind. Originally forked from `personal-jekyll-theme`.

## Commands

```bash
cargo run --release -p site -- serve          # Dev server at http://localhost:4000; rebuilds on change
cargo run --release -p site -- build          # Production build -> _site/
cargo run --release -p site -- build --no-wasm  # Skip compiling crates/canvas
cargo run --release -p site -- new "Title"    # Scaffold _posts/<today>-<slug>.md
cargo run --release -p site -- verify         # Network check of linked andygauge.github.io/<project>/ pages
cargo run --release -p site -- build --timings # Print how long each build phase took
cargo run --release -p site -- bench          # Build 20x in a scratch dir; min/median/max per phase
cargo test -p site                            # Generator unit tests
```

A `Makefile` wraps these: `make serve`, `make build`, `make build-fast` (`--no-wasm`), `make test`, `make bench`, `make verify`, `make check` (test, build, verify, the same as CI), `make post TITLE="…"`, `make setup` (adds the wasm target), `make install` (downloads a prebuilt generator into `bin/`). Run `make` with no target to list them.

Without Rust, `make install` (`scripts/install-site.sh`) downloads the latest release's generator for this OS and CPU into `bin/site`, with the compiled canvas in `bin/pkg/`. The Makefile then uses `bin/site` instead of `cargo run`; delete `bin/` to go back. With no cargo on the machine, `build` copies the canvas from the `pkg/` beside the binary instead of compiling it. `make test` still needs Rust.

`verify` runs in CI after `build`. For every `andygauge.github.io/<project>/` link in the output, it requires that the `AndyGauge/<project>` repo exists, that it has GitHub Pages enabled, and that the exact URL returns HTTP 200. A missing project page "works" when clicked, because Pages serves this site's custom 404, so only this check catches it. It uses `GITHUB_TOKEN`/`GH_TOKEN` or `gh auth token` if available.

The build needs the `wasm32-unknown-unknown` target. wasm-bindgen runs in-process through `wasm-bindgen-cli-support`, so there's no CLI to install. Its version is pinned with `=` in **both** `crates/site/Cargo.toml` and `crates/canvas/Cargo.toml`, and the two must match.

`serve` only recompiles the wasm when something under `crates/canvas/` changes. A change to the generator itself (`crates/site`) needs a restart of `serve`.

`serve` hot-reloads open pages. Each HTML response gets a script, added at serve time and never written to `_site/`, that long-polls `/__reload` (see `serve.rs`). After a successful build, a CSS-only change swaps the stylesheets in place, which keeps the ink canvas running, and any other change reloads the page. A failed build shows its error in an overlay on every open page (and on any page loaded while the build is still broken), and the next good build reloads the page. Dotfile changes, such as `.DS_Store`, are ignored.

## Deploying

`.github/workflows/pages.yml` builds and deploys on push to `master`. The Pages source is "GitHub Actions" (`build_type: workflow`). Don't switch it back to "Deploy from a branch", or GitHub runs its own Jekyll build of `master`, which fails.

`.github/workflows/release.yml` publishes the generator when a `v*` tag is pushed (`git tag v0.2.0 && git push origin v0.2.0`; bump `version` in `crates/site/Cargo.toml` to match). It builds the canvas once, then `site` for Linux (x86_64, arm64), macOS (Intel, Apple silicon) and Windows. Each archive holds the binary, `pkg/` and `LICENSE`, and the release also gets a `SHA256SUMS` file, which `install-site.sh` checks. `_site/` is build output and is gitignored; never commit it.

## Architecture — where to edit what

The home page is a stack of sections driven by data files. Follow this map:

| Change you want to make              | File to edit                                    |
| ------------------------------------ | ----------------------------------------------- |
| Reorder home sections / nav links    | `_data/sections.yml`                            |
| Add / edit a work sample             | `_data/samples.yml`                             |
| Add / edit a timeline event          | `_data/timeline.yml` (newest first)             |
| Add / edit a Booklog entry           | `_data/books.yml` (QR is generated; see below)  |
| FAQ Q&A                              | `_includes/faq.html` (duplicate an `<article class="card qa">`) |
| "What I Do" cards above the fold     | `_includes/intro.html`                          |
| Contact copy / email                 | `_includes/contact.html` + `site.email` in config |
| Site metadata, social links          | `_config.yml`                                   |
| Hero code-typing snippets            | `js/code-generator.js` (typed by `js/main.js`)  |
| Code block toolbar (language, source, copy) | `js/main.js` + `.code__*` in `css/site.css` |
| Styles                               | `css/site.css` (tokens at the top; dark mode is a token swap) |
| Background ink / matrix reveal       | `crates/canvas/src/lib.rs` (tuning constants at top) + `fluid.wgsl` |
| Blog post                            | `_posts/YYYY-MM-DD-slug.md`                     |

### The generator (`crates/site`)

- `content.rs` loads `_config.yml`, `_data/`, `_layouts/`, `_includes/`, `_posts/`, and every other file with front matter. Anything starting with `_` or `.`, the `exclude:` list in `_config.yml`, `Cargo.*`, `crates/` and `target/` stay out of the output. Everything else is copied as is.
- `build.rs` renders post bodies (Liquid, then Markdown) and wraps them in layouts. It also paginates `blog/`, generates `tags/<tag>.html` from post tags (there are no stub files), writes `css/syntax.css`, and builds the wasm into `_site/pkg/`.
- `markdown.rs` uses pulldown-cmark with smart quotes and tables, kramdown-style heading ids, and syntect highlighting into `<div class="code" data-lang>` blocks.
- `liquid_ext.rs` adds the Jekyll extras: `markdownify`, `xml_escape`, `date_to_string`, `date_to_xmlschema`, `group_by`, `post_url`, and an `include` that takes a variable when the name doesn't end in `.html` (`{% include section.include %}`).
- `books.rs` validates `_data/books.yml` against a strict schema. It requires `title`, `slug`, `category` and `description`; `kind` and `url` (`https://` only, for entries hosted off-site) are optional. Unknown keys fail the build. Every entry's QR is generated from its URL into `/img/qr/<slug>.svg`, and templates get `book.url` and `book.qr`. Never hand-write QR files or add a `qr:` key.
- After rendering, every local `src="/…"` and `href="/…"` in the output must resolve to a real file, or the build fails and lists each broken reference.
- Performance (a build is ~20 ms; check `make bench` before and after a change that could affect it):
  - Rendering runs on `rayon`: post bodies in parallel, then every output page (posts, pages, paginated blog, tags) as one parallel batch.
  - The output dir isn't wiped. `Output` overwrites what it produces, then prunes anything it didn't write (except `pkg/`). Static files are copied only when their size or mtime changed; each copy is stamped with its source's mtime.
  - `memo.rs` caches highlighted code blocks and QR SVGs in `target/site-cache/memo.bin`, keyed on input. The cache is fingerprinted with the generator binary, so rebuilding the generator invalidates it.
  - The canvas is rebuilt only when something under `crates/canvas/`, `Cargo.toml` or `Cargo.lock` is newer than `target/site-cache/canvas.stamp`. wasm-bindgen reruns only when `pkg/` is older than `canvas.wasm` or the generator.
  - Bodies with no `{{` or `{%` skip the Liquid parser entirely.
- `og.rs` renders link-preview cards: a 1200×630 PNG per post at `/og/<post path>.png` (title, date, non-year tags) plus `/og/site.png` for every other page. It renders an SVG with resvg in Inter, which is embedded from `crates/site/fonts/` (OFL), so cards are identical on every machine. A card is re-rendered only when its text changes or its file is missing; `memo` records each card's PNG size, and the file in `_site/og/` is the cache. `_includes/head.html` emits the `og:*`, `article:*` and `twitter:card` tags. A post's `description` is its `description` front matter, else its excerpt as plain text (30 words). The build fails if a page's `og:image` doesn't exist in the output.
- `markdown.rs` makes every Markdown heading a link to its own id (`<a class="anchor">`, `#` shown on hover). A heading that contains a link gets a trailing `#` link instead. Each code block gets an id, `<heading-id>-code-<n>` (numbered within its section; `code-<n>` before the first heading), so it can be linked with `#<id>`. Blocks are ordinary full-width scrolling `<pre>`s; `js/main.js` adds a toolbar above each with the language, a Link anchor (`#<id>`, which updates the URL), Copy, and, for a fence that names where its snippet comes from, ```` ```rust source=https://github.com/…/file.rs#L10-L20 ````, a labelled Source link to it (the block gets `data-source`).
- `a11y.rs` handles color contrast. `css/syntax.css` is generated from syntect themes, and every theme color is moved until it reaches WCAG AA (4.5:1) against `--bg-2` (the `pre` background) in that color scheme. Color tokens in `css/site.css` must stay `light-dark(<light>, <dark>)` pairs, because that is how the check reads them. After rendering, the build fails if any text token in `css/site.css` (`--text`, `--muted`, `--accent`, `--purple`, …) on any background token (`--bg`, `--bg-2`, `--surface*`), or any `syntax.css` rule, is below 4.5:1 in light or dark mode. If you add a token that's used as text, add it to `TEXT_TOKENS`.
- `a11y.rs` fails the build if any line of a code block is wider than 70 columns (`MAX_CODE_WIDTH`), because blocks never scroll sideways. Wrap the source (2-space indents) instead of widening anything; the error names the page, block id and line.
- `a11y.rs` also lints the markup of every HTML page the build writes (`audit_page`, then `check_pages` across pages), and the build fails listing each problem. Each page needs `<html lang>`, a non-empty `<title>` that no other page shares, and exactly one `<h1>`. Headings may not skip a level, so post bodies start at `##`, because the layout's title is the h1. Every `<img>` needs `alt`; an empty `alt=""` is only allowed with `aria-hidden="true"` (decorative). Every `<pre>` needs `tabindex="0"`, because it scrolls sideways (markdown.rs adds it; hand-written ones need it too). Links and buttons need a name (text, image alt, `aria-label` or `title`), and link text can't be "here", "this", "read more" and the like. An `<iframe>` needs a `title`, a `<table>` needs `<th>`, ids must be unique, `aria-labelledby`/`-describedby`/`-controls` must point at real ids, and every local `#fragment` link (`#x` or `/page#x`) must land on an id. Scripts and comments are skipped, and what `js/` adds at runtime isn't checked.
- Post URLs match Jekyll's: `/:categories/:yyyy/:mm/:dd/:slug.html`, with categories lowercased. A `permalink: /x` front matter value becomes `/x.html`. Don't change this; it would break inbound links.

### Liquid gotchas (the `liquid` crate is stricter than Jekyll)

- `{{ missing.key }}` and `==` against a missing key are errors, but a bare `{% if missing %}` is fine. Guard optional fields with `{% if x.y %}` before printing or comparing them.
- Keys that start with a digit need bracket syntax: `site["404-img"]`.
- There's no `site.baseurl`; it's a root user site, so use absolute paths.
- `liquid::object!` serializes its arguments through serde. A `DateTime` becomes a string, which every date filter then re-parses (and liquid compiles a regex per parse), and a nested `Object` is deep-copied. Insert `Value`s directly, and render with the borrowed `Globals` struct in `build.rs`.

### How sections render

`_data/sections.yml` is an ordered list. Each entry has `id`, `label`, `include`, and optional `off_index_url`. That single file drives both:

- `_layouts/index.html` — loops the list and `{% include section.include %}`s each partial.
- `_includes/navigation.html` — builds the nav bar from the same list. On non-home pages `off_index_url` (if set) is used instead of `/#<id>`.

To add a new home-page section: create `_includes/my-section.html` (with `<section id="my-section" class="section">`), then add an entry to `_data/sections.yml`. Nothing else.

### Styling

- `css/site.css` is hand-written. Use the `:root` tokens (`--bg`, `--surface`, `--text`, `--accent`, `--purple`, …), not raw hex. Each color token is a `light-dark()` pair. The scheme comes from `color-scheme`, which is the system setting unless the nav toggle sets `data-theme="light|dark"` on `<html>`. An inline script in `_includes/head.html` applies the saved choice (localStorage `theme`) before first paint and fires `themechange`, which `js/paint.js` listens for.
- Components: `.wrap`, `.section`, `.section__head`, `.stack`, `.grid--2/3`, `.card`, `.card--link`, `.btn--primary/--ghost`, `.badge`, `.meta`, `.prose`.
- Surfaces are translucent with a backdrop blur so the ink layer reads through. Keep body text on a `.card` or `.prose` surface.
- `<section class="col2">` with `.col2__left` / `.col2__right` gives the two-column prose/code layout inside posts.

### The canvas (`crates/canvas`)

A stable-fluids sim (wgpu, WebGPU only, no WebGL fallback). Dye `.rgb` holds ink and dye `.a` holds the matrix-reveal mask. Pointer movement paints the mask, clicks and typed hero lines drop ink, and scrolling pushes the fluid. `js/paint.js` wires up DOM events and does nothing without WebGPU or with `prefers-reduced-motion`; the CSS gradient on `body` is the fallback. It steps the canvas down a quality ladder (2x, 1x, 0.5x, 0.35x, then off) when frames are slow; from 1x down `html.ink-flat` also removes backdrop blur. `inkDebug()` in the console shows a readout with click-to-override (see README).

## Conventions

- Work on feature branches and PR into `master`.
- Home-page section content (samples, FAQ, timeline, intro cards) has been curated carefully. When adding new content, prefer appending a new entry/section over rewriting existing ones unless the user explicitly asks.
