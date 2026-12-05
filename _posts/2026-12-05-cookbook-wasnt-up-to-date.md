---
layout: post
section-type: post
title: "\"I'd Recommend the Cookbook, but It's Out of Date\""
tags: [ '2026', 'rust', 'rust-cookbook', 'open-source', 'documentation' ]
---

**TL;DR** — I was reading a Zulip thread about a viral Reddit post. A member saying they'd recommend the [Rust Cookbook](https://github.com/rust-lang-nursery/rust-cookbook), but it wasn't up to date. I took that to heart. I stopped writing new recipes, inventoried the whole book against crates.io, and filed what I found as [one tracking issue](https://github.com/rust-lang-nursery/rust-cookbook/issues/863) with 18 sub-issues. Every one of them has shipped. The book's search got rebuilt too, closing a 2017 issue that asked for it to be searchable by crate and by topic. There's a recording of it below.

## How it started

This fall a sensational Reddit post put a ten-year-old bug in front of a lot of people. The bug wasn't very critical, but it sure produced a lot of YouTube videos.

I was reading a Zulip thread about it. Toward the beginning there was some banter about the Cookbook. It quickly ended with a member had said they'd recommend it, but it wasn't up to date. That's the comment I took to heart. They were right, and as its maintainer I hadn't noticed.

## New recipes weren't enough

I had been adding recipes. New recipes are the fun part, and each one is visibly progress. But the old recipes don't stay correct on their own. Crates get abandoned, std absorbs what used to need a dependency, and major versions change APIs underneath code that still compiles because it's pinned to an old release. A reader can't tell a recipe from 2018 apart from one written last week, so one stale recipe makes the whole book look stale.

I'd been working at the edges and not looking at the dark corners: chapters I hadn't opened in years, dependencies pinned at the workspace root since before the 2021 edition. More recipes wouldn't fix that. I needed an inventory.

## The inventory

On October 24 I went through every recipe and every dependency and checked each against crates.io. Each problem became its own issue, listing the affected recipes and the proposed change, so it could be picked up and reviewed on its own. [#863](https://github.com/rust-lang-nursery/rust-cookbook/issues/863) tracks all of them, in four groups.

**Unmaintained or superseded crates.** Recipes were still teaching crates nobody should start a project with today:

- `ansi_term` → a maintained terminal-color crate ([#862](https://github.com/rust-lang-nursery/rust-cookbook/issues/862))
- `memmap` → `memmap2` ([#845](https://github.com/rust-lang-nursery/rust-cookbook/issues/845))
- `threadpool` → rayon or std scoped threads ([#846](https://github.com/rust-lang-nursery/rust-cookbook/issues/846))
- `lazy_static` → std's `LazyLock` ([#847](https://github.com/rust-lang-nursery/rust-cookbook/issues/847)), the replacement I [wrote about in 2024](/2024/12/15/lazy-static-std.html)
- `select` → `scraper` ([#848](https://github.com/rust-lang-nursery/rust-cookbook/issues/848))
- `byteorder` → std's endian methods ([#849](https://github.com/rust-lang-nursery/rust-cookbook/issues/849))
- a dead `error-chain` example removed ([#850](https://github.com/rust-lang-nursery/rust-cookbook/issues/850))

**Version upgrades.** `rusqlite` 0.32 → 0.41, `log4rs` 0.8 → 1.4 and `syslog` 5 → 7, `reqwest` 0.12 → 0.13, current `nalgebra`, `ndarray` and `approx`, and `toml`, `base64`, `image` and `rand` off their root-pinned versions ([#851](https://github.com/rust-lang-nursery/rust-cookbook/issues/851)–[#855](https://github.com/rust-lang-nursery/rust-cookbook/issues/855)). Where it made sense, a chapter moved into its own crate, so its versions can move without dragging the rest of the book along. One "bitflags" recipe turned out not to use `bitflags` at all ([#856](https://github.com/rust-lang-nursery/rust-cookbook/issues/856)).

**Housekeeping.** Unused root dependencies removed ([#857](https://github.com/rust-lang-nursery/rust-cookbook/issues/857)), `edition2018` code blocks moved forward ([#858](https://github.com/rust-lang-nursery/rust-cookbook/issues/858)), and `noplayground` on the `cc` build-script recipes, which can't run in the playground anyway ([#861](https://github.com/rust-lang-nursery/rust-cookbook/issues/861)).

**Additions the gaps pointed to.** Hashing recipes with RustCrypto's `sha2`, `hmac` and `pbkdf2` alongside `ring` ([#859](https://github.com/rust-lang-nursery/rust-cookbook/issues/859)), and `jiff` datetime recipes ([#860](https://github.com/rust-lang-nursery/rust-cookbook/issues/860)).

## Shipping it

Small issues made for small PRs, one per issue, each easy to review and easy to revert. Seventeen of the eighteen merged within five days. The last one, `noplayground` on the `cc` recipes, merged today, and I closed the tracking issue.

In the meantime, a RustSec advisory ([RUSTSEC-2026-0543](https://rustsec.org/advisories/RUSTSEC-2026-0543.html)) marked `chrono` as unmaintained. Because the `jiff` recipes were already in the book, replacing the `chrono` recipes is a follow-up ([#973](https://github.com/rust-lang-nursery/rust-cookbook/issues/973)) rather than a rewrite.

I'm also working with Dependabot to give me PRs for the version bumps so ci can do the hard job of telling me if its safe for a version bump.  I'm also thinking about how static analysis can be used to verify these things. [`cargo-moderinize`](https://github.com/andygauge/cargo-modernize) captures the work from the tracking issue into lints and exposes through language server protocol.  

## Finding a recipe

An up-to-date recipe still has to be found. In July 2017, brson opened [#246, "Overhaul visual design"](https://github.com/rust-lang-nursery/rust-cookbook/issues/246), with a short list of requirements: the book should be searchable by crate, searchable by topic, and <kbd>Ctrl</kbd>+<kbd>F</kbd> should find crate names, "where today they are graphic badges." It pointed to [#167](https://github.com/rust-lang-nursery/rust-cookbook/issues/167), where he imagined clicking a crate badge to narrow the book down to the recipes that use it. That issue stayed open for nine years.

This fall's visual overhaul closed it. The badges are text now, so the browser's find works on them, and search became an overlay ([#905](https://github.com/rust-lang-nursery/rust-cookbook/pull/905)) that matches crates and topics, not only page text:

<video controls muted playsinline preload="metadata" poster="/img/rust-cookbook-search.webp" style="width:100%;border-radius:8px;margin:1rem 0">
  <source src="/img/rust-cookbook-search.webm" type="video/webm">
  <a href="/img/rust-cookbook-search.webm">Screen recording of the Rust Cookbook's search overlay: searching for rand, concurrency and jiff (41 seconds)</a>
</video>

Here's what the recording shows:

- **<kbd>?</kbd> lists the keyboard shortcuts.** That's mdBook's help popup. It says <kbd>S</kbd> or <kbd>/</kbd> opens search, and the overlay adds <kbd>⌘</kbd>+<kbd>K</kbd> (<kbd>Ctrl</kbd>+<kbd>K</kbd> elsewhere). The magnifier in the toolbar opens it too.
- **Results start at the first character.** Matching crates, topics and recipes are listed above mdBook's full-text results, which are still there underneath. The index behind them is generated when the book builds and only downloaded the first time you search.
- **A crate's badge does four things.** The name opens its docs on docs.rs. The copy icon copies its `Cargo.toml` line (`rand = "0.10"`) and shows you what it copied. The ▶ opens starter code for the crate in the Rust Playground, for crates that have a starter. The GitHub mark opens its source repository. The recipes that use the crate are listed under it.
- **A topic's badge jumps to that section** of the book, with the number of recipes in it.
- **New recipes show up immediately.** Searching `jiff` finds the three datetime recipes from [#860](https://github.com/rust-lang-nursery/rust-cookbook/issues/860). Its badge has no ▶ because it doesn't have a Playground starter yet.

The overlay is a proper modal dialog: focus stays inside it, <kbd>Esc</kbd> or a click outside closes it, and the matches are announced to screen readers. The cookbook's `make a11y` drives all of that with the keyboard in both themes ([#918](https://github.com/rust-lang-nursery/rust-cookbook/pull/918)), so it stays that way.

## Thanks for the bad review

Nobody files an issue titled "your book is stale." People just quietly stop recommending it. The only reason I found out is that someone said it in a Zulip thread about something else entirely, and I happened to be reading.

So, thank you. Negative feedback is the most useful kind I get, because it describes the project as a stranger sees it, not as I remember it. If you open the Cookbook and something looks old, wrong or missing, [open an issue](https://github.com/rust-lang-nursery/rust-cookbook/issues/new). I'd rather hear it from you than not hear it at all.
