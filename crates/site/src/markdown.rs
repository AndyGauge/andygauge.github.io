//! Markdown -> HTML, close enough to Jekyll's kramdown output for this site:
//! smart quotes, GFM tables, kramdown-style heading ids, and server-side
//! syntax highlighting with syntect (classed spans, themed by `css/syntax.css`).

use std::collections::HashMap;
use std::sync::OnceLock;

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};
use syntect::highlighting::ThemeSet;
use syntect::html::{ClassStyle, ClassedHTMLGenerator, css_for_theme_with_class_style};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;

const CLASS_STYLE: ClassStyle = ClassStyle::SpacedPrefixed { prefix: "hl-" };

fn syntaxes() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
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
    let mut code: Option<(String, String)> = None;

    for event in Parser::new_ext(src, options()) {
        match (&mut code, event) {
            (None, Event::Start(Tag::CodeBlock(kind))) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                code = Some((lang, String::new()));
            }
            (Some((_, buf)), Event::Text(text)) => buf.push_str(&text),
            (Some(_), Event::End(TagEnd::CodeBlock)) => {
                let (lang, buf) = code.take().expect("inside code block");
                events.push(Event::Html(CowStr::from(highlight(&lang, &buf))));
            }
            (_, event) => events.push(event),
        }
    }

    assign_heading_ids(&mut events);

    let mut out = String::with_capacity(src.len() * 3 / 2);
    html::push_html(&mut out, events.into_iter());
    // kramdown's `markdown="1"` opt-in is meaningless to CommonMark (which already
    // parses Markdown after a blank line inside an HTML block); drop the noise.
    out.replace(r#" markdown="1""#, "")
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

fn highlight(lang: &str, code: &str) -> String {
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
    format!("<div class=\"code\" data-lang=\"{lang_attr}\"><pre><code>{body}</code></pre></div>\n")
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

/// Stylesheet for highlighted code: a light theme, and a dark one under
/// `prefers-color-scheme: dark`.
pub fn syntax_css() -> String {
    let themes = ThemeSet::load_defaults();
    let light = css_for_theme_with_class_style(&themes.themes["InspiredGitHub"], CLASS_STYLE)
        .expect("built-in theme");
    let dark = css_for_theme_with_class_style(&themes.themes["base16-ocean.dark"], CLASS_STYLE)
        .expect("built-in theme");
    format!(
        "/* Generated by `site build` from syntect themes. Do not edit. */\n{light}\n@media (prefers-color-scheme: dark) {{\n{dark}\n}}\n"
    )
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
    fn fenced_code_is_highlighted() {
        let html = render("```rust\nfn main() {}\n```\n");
        assert!(html.contains(r#"<div class="code" data-lang="rust">"#), "{html}");
        assert!(html.contains("hl-"), "{html}");
    }

    #[test]
    fn unknown_language_is_escaped() {
        let html = render("```nope\n<b>&</b>\n```\n");
        assert!(html.contains("&lt;b&gt;&amp;&lt;/b&gt;"), "{html}");
    }
}
