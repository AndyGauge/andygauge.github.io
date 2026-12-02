//! Link-preview cards: the 1200×630 image a chat app or social site shows when
//! someone shares a page (`og:image`). Each post gets its own, with its title,
//! date and tags; every other page shares one site card.
//!
//! A card is an SVG rendered to PNG by resvg, set in Inter, which is embedded in
//! the binary so a card renders the same on every machine. Titles wrap and shrink
//! to fit, measured with the same shaper that renders them.

use std::sync::{Arc, LazyLock};

use anyhow::{Context, Result};
use resvg::{tiny_skia, usvg};

const WIDTH: u32 = 1200;
const HEIGHT: u32 = 630;
const MARGIN: f32 = 80.0;
const TEXT: &str = "#24292f";
const MUTED: &str = "#57606a";

static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut db = usvg::fontdb::Database::new();
    db.load_font_data(include_bytes!("../fonts/inter-400.ttf").to_vec());
    db.load_font_data(include_bytes!("../fonts/inter-800.ttf").to_vec());
    Arc::new(db)
});

pub struct Card<'a> {
    pub title: &'a str,
    /// The line under the title: date and tags, or the site's description.
    pub byline: &'a str,
    /// Bottom right, e.g. `andygauge.github.io`.
    pub host: &'a str,
    /// Top left: the site's name. Empty on the site card, whose title is the name.
    pub brand: &'a str,
}

/// Where a page's card is published: `/2026/12/01/post.html` -> `/og/2026/12/01/post.png`.
pub fn path_for(url: &str) -> String {
    format!("/og/{}.png", url.trim_start_matches('/').trim_end_matches(".html"))
}

pub const SITE_CARD: &str = "/og/site.png";

pub fn png(card: &Card) -> Result<Vec<u8>> {
    let tree = usvg::Tree::from_str(&svg(card), &options()).context("card SVG")?;
    let mut pixmap = tiny_skia::Pixmap::new(WIDTH, HEIGHT).context("card pixmap")?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    pixmap.encode_png().context("encoding card PNG")
}

/// The memo key: everything the card depends on.
pub fn key(card: &Card) -> String {
    [card.title, card.byline, card.host, card.brand].join("\u{1f}")
}

fn options() -> usvg::Options<'static> {
    usvg::Options { fontdb: FONTS.clone(), font_family: "Inter".into(), ..Default::default() }
}

fn svg(card: &Card) -> String {
    // The site card's title is just the site's name, so it can be much bigger.
    let sizes: &[(f32, usize)] = if card.brand.is_empty() { &[(150.0, 1), (84.0, 2)] } else { TITLE_SIZES };
    let (size, lines) = fit_title(card.title, sizes);
    let line_height = size * 1.12;
    let title_top = if card.brand.is_empty() { 290.0 } else { 250.0 };
    let tspans: String = lines
        .iter()
        .enumerate()
        .map(|(i, line)| format!(r#"<tspan x="{MARGIN}" y="{:.0}">{}</tspan>"#, title_top + i as f32 * line_height, escape(line)))
        .collect();
    let byline_y = title_top + (lines.len() as f32 - 1.0) * line_height + if card.brand.is_empty() { 90.0 } else { 78.0 };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" viewBox="0 0 {WIDTH} {HEIGHT}">
<defs>
  <linearGradient id="title" x1="0" y1="0" x2="1" y2="0">
    <stop offset="0.3" stop-color="{TEXT}"/><stop offset="0.65" stop-color="#5a5bf0"/><stop offset="1" stop-color="#0969da"/>
  </linearGradient>
  {ink}
</defs>
<rect width="{WIDTH}" height="{HEIGHT}" fill="#ffffff"/>
<circle cx="1080" cy="560" r="420" fill="url(#ink0)"/>
<circle cx="980" cy="40" r="330" fill="url(#ink1)"/>
<circle cx="90" cy="640" r="300" fill="url(#ink2)"/>
<text x="{MARGIN}" y="118" font-weight="800" font-size="34" fill="{TEXT}">{brand}</text>
<text font-weight="800" font-size="{size:.0}" letter-spacing="{tracking:.1}" fill="url(#title)">{tspans}</text>
<text x="{MARGIN}" y="{byline_y:.0}" font-size="30" fill="{MUTED}">{byline}</text>
<text x="1120" y="566" font-size="26" text-anchor="end" fill="{MUTED}">{host}</text>
</svg>"##,
        ink = ink_gradients(),
        brand = escape(card.brand),
        tracking = -0.02 * size,
        byline = escape(card.byline),
        host = escape(card.host),
    )
}

/// Soft washes in the canvas palette, echoing the ink behind every page.
fn ink_gradients() -> String {
    [("#5a5bf0", 0.30), ("#0969da", 0.22), ("#bf3989", 0.18)]
        .iter()
        .enumerate()
        .map(|(i, (color, alpha))| {
            format!(
                r#"<radialGradient id="ink{i}"><stop offset="0" stop-color="{color}" stop-opacity="{alpha}"/><stop offset="1" stop-color="{color}" stop-opacity="0"/></radialGradient>"#
            )
        })
        .collect()
}

/// Title sizes to try, largest first, with how many lines each may take.
const TITLE_SIZES: &[(f32, usize)] = &[(84.0, 2), (72.0, 3), (62.0, 3), (54.0, 4)];

/// The largest title size whose wrapped lines fit the card, and those lines.
/// A title too long even at the smallest size is cut at four lines with an ellipsis.
fn fit_title(title: &str, sizes: &[(f32, usize)]) -> (f32, Vec<String>) {
    let max_width = WIDTH as f32 - 2.0 * MARGIN;
    for &(size, max_lines) in sizes {
        let lines = wrap(title, size, max_width);
        if lines.len() <= max_lines {
            return (size, lines);
        }
    }
    let mut lines = wrap(title, 54.0, max_width);
    lines.truncate(4);
    while text_width(&format!("{}…", lines[3]), 54.0) > max_width {
        match lines[3].rsplit_once(' ') {
            Some((head, _)) => lines[3] = head.to_string(),
            None => break,
        }
    }
    lines[3].push('…');
    (54.0, lines)
}

fn wrap(text: &str, size: f32, max_width: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if text_width(&format!("{line} {word}"), size) <= max_width => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

/// Width of `text` set in Inter ExtraBold at `size`, as the renderer will set it.
fn text_width(text: &str, size: f32) -> f32 {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="4000" height="200"><text x="0" y="150" font-weight="800" font-size="{size}" letter-spacing="{:.1}">{}</text></svg>"#,
        -0.02 * size,
        escape(text)
    );
    // No glyphs at all (an empty string) has no bounding box, and no width.
    usvg::Tree::from_str(&svg, &options()).map_or(f32::MAX, |tree| tree.root().abs_bounding_box().map_or(0.0, |b| b.width()))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(title: &str) -> Card<'_> {
        Card { title, byline: "1 Dec 2026 · #rust #webgpu", host: "andygauge.github.io", brand: "andygauge" }
    }

    #[test]
    fn cards_are_1200_by_630_pngs() {
        let png = png(&card("Steal My Site: a Rust Static Site Generator & a <WebGPU> Ink Layer")).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), WIDTH);
        assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), HEIGHT);
    }

    #[test]
    fn titles_wrap_to_fit_and_shrink_when_long() {
        let max = WIDTH as f32 - 2.0 * MARGIN;
        let (size, lines) = fit_title("Short title", TITLE_SIZES);
        assert_eq!((size, lines.len()), (84.0, 1));
        let long = "A very long title that keeps on going well past what one or two lines of large type could possibly hold on a card";
        let (size, lines) = fit_title(long, TITLE_SIZES);
        assert!(size < 84.0 && lines.len() <= 4);
        assert!(lines.iter().all(|l| text_width(l, size) <= max), "{lines:?}");
        let (_, lines) = fit_title(&long.repeat(4), TITLE_SIZES);
        assert!(lines.len() == 4 && lines[3].ends_with('…'));
    }

    #[test]
    fn cards_live_beside_their_page() {
        assert_eq!(path_for("/2026/12/01/steal-my-site.html"), "/og/2026/12/01/steal-my-site.png");
    }
}
