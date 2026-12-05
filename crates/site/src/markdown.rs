//! Markdown -> HTML, close enough to Jekyll's kramdown output for this site:
//! smart quotes, GFM tables, kramdown-style heading ids, and server-side
//! syntax highlighting with syntect (classed spans, themed by `css/syntax.css`).

use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};
use rayon::prelude::*;
use regex::Regex;
use syntect::highlighting::{Color, Theme, ThemeSet};
use syntect::html::{ClassStyle, ClassedHTMLGenerator, css_for_theme_with_class_style};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

use crate::{a11y, memo};

const CLASS_STYLE: ClassStyle = ClassStyle::SpacedPrefixed { prefix: "hl-" };

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

/// syntect compiles each grammar the first time it's used, a few milliseconds
/// per language (Oniguruma compiles one regex at a time, so this is serial). Highlighting the first uncached block of every language in
/// `bodies`, one task per language in the background, takes that cost off the
/// critical path: otherwise a post with six languages pays for all six in a row.
pub fn warm_up<'a>(bodies: impl Iterator<Item = &'a str>) {
    static FENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?ms)^```([\w+-]+)[^\n]*\n(.*?)^```").unwrap());
    let mut samples: HashMap<String, String> = HashMap::new();
    for body in bodies {
        for fence in FENCE.captures_iter(body) {
            if !memo::contains(&format!("highlight {}", &fence[1]), &fence[2]) {
                samples.entry(fence[1].to_string()).or_insert_with(|| fence[2].to_string());
            }
        }
    }
    rayon::spawn(move || {
        samples.par_iter().for_each(|(lang, code)| {
            highlight(lang, code);
        });
    });
}

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_SMART_PUNCTUATION
}

/// Render a Markdown document to HTML.
pub fn render(src: &str) -> String {
    let mut events: Vec<Event> = Vec::new();
    let mut code: Option<(String, Option<String>, String)> = None;

    for event in Parser::new_ext(src, options()) {
        match (&mut code, event) {
            (None, Event::Start(Tag::CodeBlock(kind))) => {
                let (lang, source) = match kind {
                    CodeBlockKind::Fenced(info) => fence_info(&info),
                    CodeBlockKind::Indented => (String::new(), None),
                };
                code = Some((lang, source, String::new()));
            }
            (Some((_, _, buf)), Event::Text(text)) => buf.push_str(&text),
            (Some(_), Event::End(TagEnd::CodeBlock)) => {
                let (lang, source, buf) = code.take().expect("inside code block");
                let mut block = highlight(&lang, &buf);
                // Added outside `highlight`, whose output is memoized by the code alone.
                if let Some(url) = source {
                    block.insert_str(r#"<div class="code" "#.len(), &format!(r#"data-source="{}" "#, escape_html(&url)));
                }
                events.push(Event::Html(CowStr::from(block)));
            }
            (_, event) => events.push(event),
        }
    }

    assign_heading_ids(&mut events);
    assign_code_ids(&mut events);
    let events = link_headings(events);

    let mut out = String::with_capacity(src.len() * 3 / 2);
    html::push_html(&mut out, events.into_iter());
    // kramdown's `markdown="1"` opt-in is meaningless to CommonMark (which already
    // parses Markdown after a blank line inside an HTML block); drop the noise.
    out.replace(r#" markdown="1""#, "")
}

/// A fence's info string: the language, then optional `source=<url>` naming
/// where the snippet comes from (```` ```rust source=https://github.com/… ````).
/// The code viewer links to it from its toolbar.
fn fence_info(info: &str) -> (String, Option<String>) {
    let (sources, words): (Vec<&str>, Vec<&str>) = info.split_whitespace().partition(|w| w.starts_with("source="));
    let source = sources.first().map(|w| w["source=".len()..].trim_matches('"').to_string());
    (words.first().unwrap_or(&"").to_string(), source)
}

/// kramdown `auto_ids`: lowercase, keep alphanumerics, `-` and `_`, spaces to `-`,
/// and suffix duplicates with `-1`, `-2`, ...
fn assign_heading_ids(events: &mut [Event]) {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut i = 0;
    while i < events.len() {
        if let Event::Start(Tag::Heading { id: None, .. }) = &events[i] {
            let mut text = String::new();
            let mut j = i + 1;
            while !matches!(events[j], Event::End(TagEnd::Heading(_))) {
                if let Event::Text(t) | Event::Code(t) = &events[j] {
                    text.push_str(t);
                }
                j += 1;
            }
            let mut slug: String = text
                .trim()
                .to_lowercase()
                .chars()
                .filter_map(|c| match c {
                    ' ' => Some('-'),
                    c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
                    _ => None,
                })
                .collect();
            if slug.is_empty() {
                slug = "section".into();
            }
            let n = seen.entry(slug.clone()).or_insert(0);
            if *n > 0 {
                slug = format!("{slug}-{n}");
            }
            *n += 1;
            if let Event::Start(Tag::Heading { id, .. }) = &mut events[i] {
                *id = Some(CowStr::from(slug));
            }
            i = j;
        }
        i += 1;
    }
}

/// Gives each highlighted code block an id, `<section>-code-<n>`, numbered
/// within the heading it sits under, so the code viewer can put an open block
/// in the URL. Numbering per section keeps links stable when code is added
/// elsewhere in the post. (The block's HTML is memoized by its code alone,
/// so the id is added here rather than in `highlight`.)
fn assign_code_ids(events: &mut [Event]) {
    const OPEN: &str = r#"<div class="code" "#;
    let mut section = String::from("code");
    let mut n = 0;
    for event in events.iter_mut() {
        match event {
            Event::Start(Tag::Heading { id: Some(id), .. }) => {
                section = id.to_string();
                n = 0;
            }
            Event::Html(html) if html.starts_with(OPEN) => {
                n += 1;
                let id = if section == "code" { format!("code-{n}") } else { format!("{section}-code-{n}") };
                *html = format!(r#"{OPEN}id="{id}" {}"#, &html[OPEN.len()..]).into();
            }
            _ => {}
        }
    }
}

/// Makes every heading a link to itself, so a section can be shared by clicking
/// its title. A heading that already holds a link (links can't nest) gets a
/// trailing `#` link instead.
fn link_headings(events: Vec<Event>) -> Vec<Event> {
    let mut out = Vec::with_capacity(events.len() + events.len() / 8);
    let mut open: Option<(usize, String)> = None; // (index of the heading's start in `out`, id)
    for event in events {
        match &event {
            Event::Start(Tag::Heading { id: Some(id), .. }) => {
                open = Some((out.len(), id.to_string()));
                out.push(event);
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((start, id)) = open.take() {
                    let has_link = out[start..].iter().any(|e| matches!(e, Event::Start(Tag::Link { .. })));
                    if has_link {
                        out.push(Event::InlineHtml(
                            format!(r##" <a class="anchor anchor--after" href="#{id}" aria-label="Link to this section">#</a>"##).into(),
                        ));
                    } else {
                        out.insert(start + 1, Event::InlineHtml(format!(r##"<a class="anchor" href="#{id}">"##).into()));
                        out.push(Event::InlineHtml("</a>".into()));
                    }
                }
                out.push(event);
            }
            _ => out.push(event),
        }
    }
    out
}

fn highlight(lang: &str, code: &str) -> String {
    memo::get_or_insert(&format!("highlight {lang}"), code, || highlight_uncached(lang, code))
}

fn highlight_uncached(lang: &str, code: &str) -> String {
    let token = match lang {
        "erb" | "erbruby" => "rb",
        "sh" | "zsh" | "shell" | "console" => "bash",
        "javascript" => "js",
        "yml" => "yaml",
        other => other,
    };
    let body = syntaxes()
        .find_syntax_by_token(token)
        .filter(|_| !token.is_empty())
        .and_then(|syntax| {
            let mut generator =
                ClassedHTMLGenerator::new_with_class_style(syntax, syntaxes(), CLASS_STYLE);
            for line in LinesWithEndings::from(code) {
                generator
                    .parse_html_for_line_which_includes_newline(line)
                    .ok()?;
            }
            Some(generator.finalize())
        })
        .unwrap_or_else(|| escape_html(code));
    let lang_attr = if lang.is_empty() { "text" } else { lang };
    format!("<div class=\"code\" data-lang=\"{lang_attr}\"><pre tabindex=\"0\"><code>{body}</code></pre></div>\n")
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// The first `<p>` of rendered HTML, which is what Jekyll uses as a default excerpt.
pub fn first_paragraph(html: &str) -> String {
    match (html.find("<p>"), html.find("</p>")) {
        (Some(start), Some(end)) if end > start => html[start..end + 4].to_string(),
        _ => String::new(),
    }
}

/// Stylesheet for highlighted code. Each theme applies when the nav toggle
/// picks its scheme (`data-theme` on `<html>`), or with no pick, when the
/// system prefers it; the selectors are exclusive so neither leaks into the
/// other. Every theme colour is nudged until it meets WCAG AA on the `pre`
/// background the site actually uses (see [`a11y`]).
pub fn syntax_css(site_css: &str) -> anyhow::Result<String> {
    let (light_tokens, dark_tokens) = a11y::tokens(site_css)?;
    let themes = ThemeSet::load_defaults();
    let css = |name: &str, tokens, scheme: &str, other: &str| -> anyhow::Result<String> {
        let bg = a11y::token_color(tokens, a11y::CODE_BACKGROUND)?;
        let rules = css_for_theme_with_class_style(&legible_theme(&themes.themes[name], bg), CLASS_STYLE)?;
        Ok(format!(
            "@media (prefers-color-scheme: {scheme}) {{\n:root:not([data-theme=\"{other}\"]) {{\n{rules}\n}}\n}}\n\
             :root[data-theme=\"{scheme}\"] {{\n{rules}\n}}\n"
        ))
    };
    Ok(format!(
        "/* Generated by `site build` from syntect themes. Do not edit. */\n{}{}\n{}",
        css("InspiredGitHub", &light_tokens, "light", "dark")?,
        a11y::SYNTAX_DARK_MARKER,
        css("base16-ocean.dark", &dark_tokens, "dark", "light")?,
    ))
}

/// `theme` drawn on `bg`, with every foreground adjusted to be legible there.
fn legible_theme(theme: &Theme, bg: a11y::Rgb) -> Theme {
    let to_rgb = |c: Color| a11y::Rgba(a11y::Rgb { r: c.r, g: c.g, b: c.b }, f64::from(c.a) / 255.0);
    let from_rgb = |c: a11y::Rgb| Color { r: c.r, g: c.g, b: c.b, a: 0xff };
    let mut theme = theme.clone();
    theme.settings.background = Some(from_rgb(bg));
    if let Some(fg) = theme.settings.foreground.as_mut() {
        *fg = from_rgb(a11y::legible(to_rgb(*fg).over(bg), bg));
    }
    for item in &mut theme.scopes {
        let under = item.style.background.map_or(bg, |b| to_rgb(b).over(bg));
        if let Some(fg) = item.style.foreground.as_mut() {
            *fg = from_rgb(a11y::legible(to_rgb(*fg).over(under), under));
        }
    }
    theme
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_ids_match_kramdown() {
        let html = render("## The problem\n\n## What's next?\n\n## The problem\n");
        assert!(html.contains(r#"<h2 id="the-problem">"#), "{html}");
        assert!(html.contains(r#"<h2 id="whats-next">"#), "{html}");
        assert!(html.contains(r#"<h2 id="the-problem-1">"#), "{html}");
    }

    #[test]
    fn code_blocks_are_numbered_within_their_section() {
        let html = render("```sh\na\n```\n\n## Setup\n\n```sh\nb\n```\n\n```sh\nc\n```\n\n## Run\n\n```sh\nb\n```\n");
        let ids: Vec<&str> = html.match_indices(r#"<div class="code" id=""#).map(|(i, m)| html[i + m.len()..].split('"').next().unwrap()).collect();
        assert_eq!(ids, ["code-1", "setup-code-1", "setup-code-2", "run-code-1"], "{html}");
    }

    #[test]
    fn headings_link_to_themselves() {
        let html = render("## The `site` crate\n\n### See [the docs](https://example.com)\n");
        assert!(html.contains(r##"<h2 id="the-site-crate"><a class="anchor" href="#the-site-crate">The <code>site</code> crate</a></h2>"##), "{html}");
        assert!(html.contains(r##"the docs</a> <a class="anchor anchor--after" href="#see-the-docs" aria-label="Link to this section">#</a></h3>"##), "{html}");
    }

    #[test]
    fn fenced_code_is_highlighted() {
        let html = render("```rust\nfn main() {}\n```\n");
        assert!(html.contains(r#"<div class="code" id="code-1" data-lang="rust">"#), "{html}");
        assert!(html.contains("hl-"), "{html}");
    }

    #[test]
    fn fence_source_becomes_data_source() {
        let html = render("```rust source=https://github.com/a/b/blob/main/x.rs#L1-L2\nfn main() {}\n```\n\n```rust\nfn main() {}\n```\n\n``` source=/x.txt\nplain\n```\n");
        assert!(html.contains(r#"<div class="code" id="code-1" data-source="https://github.com/a/b/blob/main/x.rs#L1-L2" data-lang="rust">"#), "{html}");
        assert!(html.contains(r#"<div class="code" id="code-2" data-lang="rust">"#), "{html}");
        assert!(html.contains(r#"<div class="code" id="code-3" data-source="/x.txt" data-lang="text">"#), "{html}");
    }

    #[test]
    fn unknown_language_is_escaped() {
        let html = render("```nope\n<b>&</b>\n```\n");
        assert!(html.contains("&lt;b&gt;&amp;&lt;/b&gt;"), "{html}");
    }
}
