//! Colour-contrast accessibility: WCAG 2.x contrast math, a nudge that makes a
//! foreground colour legible on a background, and a build check over the
//! generated stylesheets.
//!
//! The check reads the `:root` tokens from `css/site.css` (colour tokens are
//! `light-dark(<light>, <dark>)` pairs) and both halves of `css/syntax.css`,
//! and fails the build if any text colour falls below WCAG AA for body text.

use std::collections::HashMap;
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
