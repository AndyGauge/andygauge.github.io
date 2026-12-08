//! Accessibility checks the build runs on its own output.
//!
//! Colour contrast: WCAG 2.x contrast math, a nudge that makes a foreground
//! colour legible on a background, and a check that reads the `:root` tokens
//! from `css/site.css` (colour tokens are `light-dark(<light>, <dark>)` pairs)
//! and both halves of `css/syntax.css`, failing the build if any text colour
//! falls below WCAG AA for body text.
//!
//! Markup: [`audit_page`] lints each HTML page as it's written (names, alt text,
//! headings, ids, focusable scroll regions), and [`check_pages`] adds the checks
//! that need every page (unique titles, `#fragment` links that land). Only the
//! HTML the build writes is checked; what `js/` adds at runtime is not.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result, bail};
use regex::Regex;

/// WCAG AA minimum for normal-size text.
pub const MIN_CONTRAST: f64 = 4.5;

/// Separates the light and dark halves of the generated `css/syntax.css`.
pub const SYNTAX_DARK_MARKER: &str = "/* ---- dark ---- */";

/// Tokens used as text colour.
const TEXT_TOKENS: &[&str] = &["--text", "--text-2", "--muted", "--accent", "--accent-hover", "--success", "--purple"];
/// Tokens used as a background behind text. Translucent ones are composited over `--bg`.
const BACKGROUND_TOKENS: &[&str] = &["--bg", "--bg-2", "--surface", "--surface-strong"];
/// The background code blocks (`pre`) sit on.
pub const CODE_BACKGROUND: &str = "--bg-2";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    const WHITE: Rgb = Rgb { r: 255, g: 255, b: 255 };
    const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };

    fn luminance(self) -> f64 {
        let channel = |c: u8| {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// `self` at `t` (0..=1) of the way towards `other`.
    fn mix(self, other: Rgb, t: f64) -> Rgb {
        let lerp = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * t).round() as u8;
        Rgb { r: lerp(self.r, other.r), g: lerp(self.g, other.g), b: lerp(self.b, other.b) }
    }
}

impl std::fmt::Display for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }
}

/// A colour with alpha (0..=1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba(pub Rgb, pub f64);

impl Rgba {
    /// Composite over an opaque backdrop.
    pub fn over(self, backdrop: Rgb) -> Rgb {
        backdrop.mix(self.0, self.1)
    }
}

/// Parse `#rgb`, `#rrggbb`, `#rrggbbaa`, or `rgb(r g b / a)` (commas allowed).
pub fn parse_color(s: &str) -> Option<Rgba> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
        return match hex.len() {
            3 => {
                let n = |i: usize| u8::from_str_radix(&hex[i..=i], 16).ok().map(|v| v * 17);
                Some(Rgba(Rgb { r: n(0)?, g: n(1)?, b: n(2)? }, 1.0))
            }
            6 => Some(Rgba(Rgb { r: byte(0)?, g: byte(2)?, b: byte(4)? }, 1.0)),
            8 => Some(Rgba(Rgb { r: byte(0)?, g: byte(2)?, b: byte(4)? }, f64::from(byte(6)?) / 255.0)),
            _ => None,
        };
    }
    let inner = s.strip_prefix("rgba(").or_else(|| s.strip_prefix("rgb("))?.strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(|c: char| c == ',' || c == '/' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
    let channel = |p: &str| p.parse::<f64>().ok().map(|v| v.clamp(0.0, 255.0).round() as u8);
    let alpha = match parts.get(3) {
        Some(a) => match a.strip_suffix('%') {
            Some(pct) => pct.parse::<f64>().ok()? / 100.0,
            None => a.parse().ok()?,
        },
        None => 1.0,
    };
    Some(Rgba(Rgb { r: channel(parts.first()?)?, g: channel(parts.get(1)?)?, b: channel(parts.get(2)?)? }, alpha))
}

/// WCAG contrast ratio, 1..=21.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (a.luminance(), b.luminance());
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// `fg` if it already meets [`MIN_CONTRAST`] on `bg`; otherwise the nearest
/// colour along the line towards white or black (whichever `bg` contrasts
/// with more) that does. Keeps the hue family of syntax themes intact.
pub fn legible(fg: Rgb, bg: Rgb) -> Rgb {
    if contrast(fg, bg) >= MIN_CONTRAST {
        return fg;
    }
    let target = if contrast(Rgb::WHITE, bg) >= contrast(Rgb::BLACK, bg) { Rgb::WHITE } else { Rgb::BLACK };
    (1..=100).map(|i| fg.mix(target, f64::from(i) / 100.0)).find(|c| contrast(*c, bg) >= MIN_CONTRAST).unwrap_or(target)
}

/// Custom properties of the first `:root` block, resolved for the light and
/// the dark scheme: `light-dark(a, b)` gives `a` to one and `b` to the other.
pub fn tokens(site_css: &str) -> Result<(HashMap<String, String>, HashMap<String, String>)> {
    static ROOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r":root\s*\{([^}]*)\}").unwrap());
    static VAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(--[\w-]+)\s*:\s*([^;]+);").unwrap());
    let css = strip_comments(site_css);
    let root = &ROOT.captures(&css).context("css/site.css has no :root block")?[1];
    let (mut light, mut dark) = (HashMap::new(), HashMap::new());
    for var in VAR.captures_iter(root) {
        let value = var[2].trim();
        let (l, d) = light_dark(value).unwrap_or((value, value));
        light.insert(var[1].to_string(), l.to_string());
        dark.insert(var[1].to_string(), d.to_string());
    }
    Ok((light, dark))
}

/// The two arguments of a value that is exactly `light-dark(a, b)`.
fn light_dark(value: &str) -> Option<(&str, &str)> {
    let args = value.strip_prefix("light-dark(")?.strip_suffix(')')?;
    let mut depth = 0;
    for (i, c) in args.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => return Some((args[..i].trim(), args[i + 1..].trim())),
            _ => {}
        }
    }
    None
}

/// The opaque colour of a token, compositing translucent values over `--bg`.
pub fn token_color(tokens: &HashMap<String, String>, name: &str) -> Result<Rgb> {
    let color = |name: &str| -> Result<Rgba> {
        let raw = tokens.get(name).with_context(|| format!("css/site.css: missing token {name}"))?;
        parse_color(raw).with_context(|| format!("css/site.css: can't parse {name}: {raw}"))
    };
    let bg = color("--bg")?;
    Ok(color(name)?.over(bg.over(Rgb::WHITE)))
}

/// Check `<out>/css/site.css` and `<out>/css/syntax.css`; fail listing every pair below [`MIN_CONTRAST`].
pub fn check(out: &Path) -> Result<()> {
    let site_css = fs::read_to_string(out.join("css/site.css")).context("reading css/site.css")?;
    let syntax_css = fs::read_to_string(out.join("css/syntax.css")).context("reading css/syntax.css")?;
    let failures = failures(&site_css, &syntax_css)?;
    if !failures.is_empty() {
        bail!("{} colour pair(s) below WCAG AA {MIN_CONTRAST}:1:\n{}", failures.len(), failures.join("\n"));
    }
    Ok(())
}

fn failures(site_css: &str, syntax_css: &str) -> Result<Vec<String>> {
    let (light, dark) = tokens(site_css)?;
    let (syntax_light, syntax_dark) =
        syntax_css.split_once(SYNTAX_DARK_MARKER).context("css/syntax.css has no dark-mode half")?;
    let mut failures = Vec::new();
    for (scheme, tokens, syntax) in [("light", &light, syntax_light), ("dark", &dark, syntax_dark)] {
        let mut report = |what: String, fg: Rgb, bg: Rgb| {
            let ratio = contrast(fg, bg);
            if ratio < MIN_CONTRAST {
                failures.push(format!("  {scheme}: {what}: {fg} on {bg} is {ratio:.2}:1"));
            }
        };
        for fg in TEXT_TOKENS {
            for bg in BACKGROUND_TOKENS {
                report(format!("site.css {fg} on {bg}"), token_color(tokens, fg)?, token_color(tokens, bg)?);
            }
        }
        // Inline `code` is --text on --accent-soft, over a surface.
        let surface = token_color(tokens, "--surface")?;
        let soft = tokens.get("--accent-soft").and_then(|v| parse_color(v)).context("css/site.css: bad --accent-soft")?;
        report("site.css inline code (--text on --accent-soft)".into(), token_color(tokens, "--text")?, soft.over(surface));

        let code_bg = token_color(tokens, CODE_BACKGROUND)?;
        for (selector, fg, bg) in syntax_rules(syntax) {
            let fg = fg.over(code_bg);
            let bg = bg.map_or(code_bg, |bg| bg.over(code_bg));
            report(format!("syntax.css {selector}"), fg, bg);
        }
    }
    // The generated syntax.css repeats each theme (system preference and toggle).
    failures.dedup();
    Ok(failures)
}

/// What the build learns about one HTML page: its own problems, plus what
/// [`check_pages`] needs to check it against the rest of the site.
#[derive(Debug, Default)]
pub struct PageAudit {
    pub problems: Vec<String>,
    ids: HashSet<String>,
    title: String,
    /// `(path, fragment)` for every local `href` with a `#fragment`; an empty path is this page.
    fragments: Vec<(String, String)>,
}

/// Link text that says nothing out of context (WCAG 2.4.4), compared lowercased.
const VAGUE_LINK_TEXT: &[&str] = &["here", "click here", "this", "link", "more", "read more", "this link"];

/// Widest a line of a code block may be, in characters. Blocks never scroll
/// sideways, so the source has to be wrapped to fit.
pub const MAX_CODE_WIDTH: usize = 70;

/// Problems for every line of a highlighted code block wider than [`MAX_CODE_WIDTH`].
fn code_width_problems(html: &str) -> Vec<String> {
    static BLOCK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?s)<div class="code"(?: id="([^"]*)")?[^>]*><pre[^>]*><code>(.*?)</code></pre>"#).unwrap());
    static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());
    let mut problems = Vec::new();
    for cap in BLOCK.captures_iter(html) {
        let id = cap.get(1).map_or("", |m| m.as_str());
        let text = TAGS.replace_all(&cap[2], "").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&");
        for (n, line) in text.lines().enumerate() {
            let width = line.chars().count();
            if width > MAX_CODE_WIDTH {
                problems.push(format!("code block {id} line {} is {width} columns wide (max {MAX_CODE_WIDTH}): {}", n + 1, line.trim()));
            }
        }
    }
    problems
}

/// Lint one page of HTML. The build fails if any page has a problem.
pub fn audit_page(html: &str) -> PageAudit {
    // Opening tags, the closing tags of the elements that need a name, and comments.
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<!--|<[a-z][^>]*>|</(?:a|button)\s*>").unwrap());
    static TITLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<title>(.*?)</title>").unwrap());
    static TABLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<table\b.*?</table>").unwrap());

    /// An open `<a href>` or `<button>`, waiting for its closing tag to be named.
    struct Control<'a> {
        tag: &'a str,
        content_start: usize,
        labelled: bool,
        link: bool,
        image_alt: bool,
    }

    let mut page = PageAudit::default();
    page.problems.extend(code_width_problems(html));
    let mut problem = |p: String| page.problems.push(p);
    let mut h1s = 0;
    let mut last_heading = 0;
    let mut has_lang = false;
    let mut refs = Vec::new();
    let mut ids = Vec::new();
    let mut open: Option<Control> = None;

    let mut at = 0;
    while let Some(m) = TAG.find_at(html, at) {
        let tag = m.as_str();
        at = m.end();
        // Comments, scripts and the like aren't markup on the page: skip past them.
        if tag == "<!--" {
            at = html[at..].find("-->").map_or(html.len(), |end| at + end + 3);
            continue;
        }
        if tag.starts_with("</") {
            let Some(control) = open.take() else { continue };
            let text = plain_text(&html[control.content_start..m.start()]);
            let name = if control.link { "a" } else { "button" };
            if text.is_empty() && !control.image_alt && !control.labelled {
                problem(format!("<{name}> has no accessible name (add text or aria-label): {}", snippet(control.tag)));
            } else if control.link && !control.labelled && VAGUE_LINK_TEXT.contains(&text.to_lowercase().as_str()) {
                problem(format!("link text \"{text}\" doesn't say where it goes: {}", snippet(control.tag)));
            }
            continue;
        }
        let name_len = tag[1..].find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(tag.len() - 1);
        let name = tag[1..1 + name_len].to_ascii_lowercase();
        if let Some(close) = ["script", "style", "template"].iter().find(|&&raw| name == raw).map(|raw| format!("</{raw}"))
        {
            at = html[at..].find(&close).map_or(html.len(), |end| at + end);
            continue;
        }
        let attrs = attributes(tag[1 + name_len..].trim_end_matches('>'));
        let get = |key: &str| attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_ref());
        let filled = |key: &str| get(key).is_some_and(|v| !v.trim().is_empty());
        if let Some(id) = get("id") {
            ids.push(id.to_string());
        }
        for key in ["aria-labelledby", "aria-describedby", "aria-controls"] {
            refs.extend(get(key).into_iter().flat_map(str::split_whitespace).map(|id| (key, id.to_string())));
        }
        match name.as_str() {
            "html" => has_lang = filled("lang"),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = usize::from(name.as_bytes()[1] - b'0');
                h1s += usize::from(level == 1);
                if level > last_heading + 1 {
                    let from = if last_heading == 0 { "the start of the page".to_string() } else { format!("<h{last_heading}>") };
                    problem(format!("<h{level}> follows {from}, skipping a level: {}", snippet(tag)));
                }
                last_heading = level;
            }
            "img" => match get("alt") {
                None => problem(format!("image has no alt text: {}", snippet(tag))),
                // Empty alt hides an image from screen readers, so it has to be on purpose.
                Some(alt) if alt.trim().is_empty() && get("aria-hidden") != Some("true") && get("role") != Some("presentation") => {
                    problem(format!("image has empty alt text (describe it, or mark it aria-hidden=\"true\" if decorative): {}", snippet(tag)))
                }
                Some(alt) if !alt.trim().is_empty() => {
                    if let Some(control) = open.as_mut() {
                        control.image_alt = true;
                    }
                }
                _ => {}
            },
            // Every pre scrolls sideways (overflow-x: auto in site.css), and a scroll
            // region must take keyboard focus so it can be scrolled without a mouse.
            "pre" if get("tabindex") != Some("0") => problem(format!("<pre> needs tabindex=\"0\" to be scrollable by keyboard: {}", snippet(tag))),
            "iframe" if !filled("title") => problem(format!("iframe has no title: {}", snippet(tag))),
            "a" | "button" if name == "button" || get("href").is_some() => {
                if let Some((path, fragment)) = get("href").and_then(|h| h.split_once('#'))
                    && (path.is_empty() || path.starts_with('/') && !path.starts_with("//"))
                    && !fragment.is_empty()
                    && fragment != "top"
                {
                    page.fragments.push((path.to_string(), fragment.to_string()));
                }
                open = Some(Control {
                    tag,
                    content_start: m.end(),
                    labelled: ["aria-label", "aria-labelledby", "title"].iter().any(|k| filled(k)),
                    link: name == "a",
                    image_alt: false,
                });
            }
            _ => {}
        }
    }

    for table in TABLE.find_iter(html) {
        if !table.as_str().contains("<th") {
            problem(format!("table has no header cells (<th>): {}", snippet(table.as_str())));
        }
    }
    if !has_lang {
        problem("<html> has no lang attribute".into());
    }
    if h1s != 1 {
        problem(format!("page has {h1s} <h1> elements; it needs exactly one"));
    }
    let mut seen = HashSet::new();
    for id in &ids {
        if !seen.insert(id.as_str()) {
            problem(format!("id \"{id}\" is used more than once"));
        }
    }
    for (key, id) in refs {
        if !seen.contains(id.as_str()) {
            problem(format!("{key} points at id \"{id}\", which isn't on the page"));
        }
    }
    page.problems.dedup();
    page.title = TITLE.captures(html).map(|t| plain_text(&t[1])).unwrap_or_default();
    if page.title.is_empty() {
        page.problems.push("page has no <title>".into());
    }
    page.ids = ids.into_iter().collect();
    page
}

/// Problems on every page, plus the cross-page checks: no two pages share a
/// `<title>` (WCAG 2.4.2), and every local `#fragment` link lands on an id.
/// `pages` maps each page's output path (`blog/index.html`) to its audit.
pub fn check_pages(pages: &HashMap<String, PageAudit>) -> Result<()> {
    let mut problems: Vec<String> =
        pages.iter().flat_map(|(path, page)| page.problems.iter().map(move |p| format!("  {path}: {p}"))).collect();

    let mut titles: HashMap<&str, Vec<&str>> = HashMap::new();
    for (path, page) in pages {
        titles.entry(page.title.as_str()).or_default().push(path);
    }
    for (title, mut paths) in titles.into_iter().filter(|(t, p)| !t.is_empty() && p.len() > 1) {
        paths.sort();
        problems.push(format!("  {} pages share the title \"{title}\": {}", paths.len(), paths.join(", ")));
    }

    for (path, page) in pages {
        for (target, fragment) in &page.fragments {
            let target_path = if target.is_empty() {
                path.clone()
            } else if target.ends_with('/') {
                format!("{}index.html", target.trim_start_matches('/'))
            } else {
                let t = target.trim_start_matches('/');
                if pages.contains_key(t) { t.to_string() } else { format!("{t}.html") }
            };
            // A link to a page that isn't HTML (or isn't built) is check_references' business.
            let Some(target_page) = pages.get(&target_path) else { continue };
            if !target_page.ids.contains(fragment) {
                problems.push(format!("  {path}: link to {target}#{fragment}, but {target_path} has no id \"{fragment}\""));
            }
        }
    }

    if !problems.is_empty() {
        problems.sort();
        bail!("{} accessibility problem(s) in the HTML:\n{}", problems.len(), problems.join("\n"));
    }
    Ok(())
}

/// `(name, value)` for each attribute in a tag's attribute text. A bare
/// attribute (`hidden`) has an empty value. Hand-rolled: it runs on every tag.
fn attributes(attrs: &str) -> Vec<(&str, std::borrow::Cow<'_, str>)> {
    let mut out = Vec::new();
    let mut rest = attrs;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');
        if rest.is_empty() {
            return out;
        }
        let name_end = rest.find(|c: char| c.is_ascii_whitespace() || c == '=' || c == '/').unwrap_or(rest.len());
        let name = &rest[..name_end];
        rest = rest[name_end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            (value, rest) = match after.chars().next() {
                Some(q @ ('"' | '\'')) => match after[1..].find(q) {
                    Some(end) => (&after[1..1 + end], &after[end + 2..]),
                    None => (&after[1..], ""),
                },
                _ => {
                    let end = after.find(|c: char| c.is_ascii_whitespace()).unwrap_or(after.len());
                    (&after[..end], &after[end..])
                }
            };
        }
        let value = if value.contains('&') { decode_entities(value).into() } else { value.into() };
        out.push((name, value));
    }
}

/// Text content: tags removed, common entities decoded, whitespace collapsed.
fn plain_text(html: &str) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());
    decode_entities(&TAG.replace_all(html, " ")).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_entities(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&nbsp;", " ").replace("&amp;", "&")
}

/// A tag or element, shortened for an error message.
fn snippet(html: &str) -> String {
    let flat = html.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(100) {
        Some((i, _)) => format!("{}…", &flat[..i]),
        None => flat,
    }
}

/// `(selector, color, background-color)` for every rule that sets `color`.
fn syntax_rules(css: &str) -> Vec<(String, Rgba, Option<Rgba>)> {
    static RULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([^{}]+)\{([^{}]*)\}").unwrap());
    static PROP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|[;\s])(color|background-color)\s*:\s*([^;]+);").unwrap());
    let css = strip_comments(css);
    RULE.captures_iter(&css)
        .filter_map(|rule| {
            let (mut fg, mut bg) = (None, None);
            for prop in PROP.captures_iter(&rule[2]) {
                let value = parse_color(&prop[2]);
                if &prop[1] == "color" { fg = value } else { bg = value }
            }
            let selector = rule[1].split_whitespace().collect::<Vec<_>>().join(" ");
            Some((selector, fg?, bg))
        })
        .collect()
}

fn strip_comments(css: &str) -> String {
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").unwrap());
    COMMENT.replace_all(css, "").into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_lines_wider_than_the_limit_are_problems() {
        let long = "x".repeat(MAX_CODE_WIDTH + 1);
        let fits = "y".repeat(MAX_CODE_WIDTH);
        // Markup and entities don't count; `&lt;` is one column.
        let html = format!(
            r#"<div class="code" id="a-code-1" data-lang="rs"><pre tabindex="0"><code><span class="k">{fits}</span>
{long}
&lt;</code></pre></div>"#
        );
        let problems = code_width_problems(&html);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("a-code-1") && problems[0].contains("line 2"), "{problems:?}");
    }

    fn hex(s: &str) -> Rgb {
        parse_color(s).unwrap().0
    }

    #[test]
    fn contrast_matches_wcag() {
        assert!((contrast(Rgb::BLACK, Rgb::WHITE) - 21.0).abs() < 1e-9);
        assert!((contrast(hex("#777777"), Rgb::WHITE) - 4.48).abs() < 0.01);
    }

    #[test]
    fn parses_css_colors() {
        assert_eq!(parse_color("#fff"), Some(Rgba(Rgb::WHITE, 1.0)));
        assert_eq!(parse_color("rgb(255 255 255 / 0.5)"), Some(Rgba(Rgb::WHITE, 0.5)));
        assert_eq!(parse_color("#00000080").unwrap().0, Rgb::BLACK);
    }

    #[test]
    fn splits_light_dark_pairs() {
        assert_eq!(light_dark("light-dark(rgb(1 2 3 / 0.5), #fff)"), Some(("rgb(1 2 3 / 0.5)", "#fff")));
        assert_eq!(light_dark("#fff"), None);
    }

    #[test]
    fn legible_fixes_low_contrast_both_ways() {
        let dark_bg = hex("#161b22");
        let fixed = legible(hex("#65737e"), dark_bg);
        assert!(contrast(fixed, dark_bg) >= MIN_CONTRAST);
        let light_bg = hex("#f6f8fa");
        let fixed = legible(hex("#b3b3b3"), light_bg);
        assert!(contrast(fixed, light_bg) >= MIN_CONTRAST);
        assert_eq!(legible(Rgb::BLACK, Rgb::WHITE), Rgb::BLACK);
    }

    fn page(body: &str) -> String {
        format!(r#"<!DOCTYPE html><html lang="en"><head><title>T</title></head><body><h1>Title</h1>{body}</body></html>"#)
    }

    fn problems(body: &str) -> Vec<String> {
        audit_page(&page(body)).problems
    }

    #[test]
    fn a_clean_page_passes() {
        let body = r##"<h2 id="a">A</h2><h3>B</h3><h2>C</h2>
            <a href="#a">Section A</a> <a href="/x" aria-label="Home"><i class="fas fa-home"></i></a>
            <a href="/y"><img src="/y.png" alt="Y"></a> <img src="/deco.png" alt="" aria-hidden="true">
            <button aria-label="Close"><i></i></button> <pre tabindex="0"><code>x</code></pre>
            <iframe src="/v" title="Video"></iframe> <table><tr><th>h</th></tr></table>
            <p id="d">x</p><input aria-describedby="d">
            <script>document.write('<img src=x><h4>')</script><!-- <h5> -->"##;
        assert_eq!(problems(body), Vec::<String>::new());
    }

    #[test]
    fn each_rule_catches_its_problem() {
        let cases = [
            (r#"<img src="/a.png">"#, "no alt text"),
            (r#"<img src="/a.png" alt="">"#, "empty alt text"),
            ("<h3>Too deep</h3>", "<h3> follows <h1>"),
            ("<h1>Again</h1>", "2 <h1> elements"),
            ("<pre><code>x</code></pre>", "tabindex"),
            (r#"<a href="/x"><i class="fas fa-home"></i></a>"#, "<a> has no accessible name"),
            ("<button><i></i></button>", "<button> has no accessible name"),
            (r#"<a href="/x">Click here</a>"#, "doesn't say where it goes"),
            (r#"<iframe src="/v"></iframe>"#, "iframe has no title"),
            ("<table><tr><td>x</td></tr></table>", "no header cells"),
            (r#"<p id="x"></p><p id="x"></p>"#, "\"x\" is used more than once"),
            (r#"<div aria-labelledby="nope"></div>"#, "isn't on the page"),
        ];
        for (body, expected) in cases {
            let found = problems(body);
            assert!(found.len() == 1 && found[0].contains(expected), "{body}: {found:?}");
        }
        let bare = audit_page("<p>no document</p>").problems;
        for expected in ["no lang", "0 <h1>", "no <title>"] {
            assert!(bare.iter().any(|p| p.contains(expected)), "{expected}: {bare:?}");
        }
    }

    #[test]
    fn titles_are_unique_and_fragment_links_land() {
        let pages = |a: &str, b: &str| -> HashMap<String, PageAudit> {
            [("index.html", a), ("blog/index.html", b)].into_iter().map(|(p, html)| (p.into(), audit_page(html))).collect()
        };
        let ok = pages(&page(r##"<a href="/blog/#x">x</a>"##), &page(r##"<h2 id="x">X</h2><a href="/#top">top</a>"##).replace("<title>T", "<title>B"));
        assert!(check_pages(&ok).is_ok());

        let err = check_pages(&pages(&page(""), &page(""))).unwrap_err().to_string();
        assert!(err.contains(r#"2 pages share the title "T""#), "{err}");
        let err = check_pages(&pages(&page(r##"<a href="/blog/#gone">x</a> <a href="#gone">y</a>"##), &page("").replace("<title>T", "<title>B")))
            .unwrap_err()
            .to_string();
        assert!(err.contains("index.html: link to /blog/#gone, but blog/index.html has no id \"gone\""), "{err}");
        assert!(err.contains("index.html: link to #gone, but index.html has no id"), "{err}");
    }

    #[test]
    fn check_flags_low_contrast_syntax_colors() {
        let dark_on_light = "light-dark(#000, #fff)";
        let light_on_dark = "light-dark(#fff, #000)";
        let site = format!(
            ":root {{ --bg: {light_on_dark}; --bg-2: {light_on_dark}; --surface: {light_on_dark}; \
             --surface-strong: rgb(255 255 255 / 0.9); --text: {dark_on_light}; --text-2: {dark_on_light}; \
             --muted: {dark_on_light}; --accent: {dark_on_light}; --accent-hover: {dark_on_light}; \
             --success: {dark_on_light}; --purple: {dark_on_light}; \
             --accent-soft: light-dark(rgb(0 0 0 / 0.1), rgb(255 255 255 / 0.1)); }}"
        );
        let syntax = format!(
            ":root {{ .hl-comment {{ color: #eeeeee; }} }}\n{SYNTAX_DARK_MARKER}\n:root {{ .hl-comment {{ color: #ffffff; }} }}"
        );
        let found = failures(&site, &syntax).unwrap();
        assert!(found[0].contains("light: syntax.css .hl-comment"), "{found:?}");
        // --surface-strong isn't a light-dark() pair, so every text token fails on it in dark mode.
        let dark: Vec<_> = found[1..].iter().filter(|f| f.contains("dark: site.css") && f.contains("on --surface-strong")).collect();
        assert_eq!(dark.len(), TEXT_TOKENS.len(), "{found:?}");
        assert_eq!(found.len(), 1 + TEXT_TOKENS.len(), "{found:?}");
    }
}


