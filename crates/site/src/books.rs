//! The Booklog (`_data/books.yml`). Entries are checked against a strict schema,
//! and every entry's QR code is generated from its URL at build time. An entry
//! can't ship without a QR, and a QR can't point anywhere but its entry.

use std::collections::HashSet;

use anyhow::{Context, Result, bail};
use qrcode::render::svg;
use qrcode::{EcLevel, QrCode};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Book {
    pub title: String,
    /// GitHub repo name; the book lives at `andygauge.github.io/<slug>/`
    /// unless `url` says otherwise. Also names the QR file.
    pub slug: String,
    /// For entries hosted elsewhere (products with their own domain).
    pub url: Option<String>,
    pub category: String,
    pub kind: Option<String>,
    pub description: String,
}

impl Book {
    pub fn url(&self) -> String {
        match &self.url {
            Some(url) => url.clone(),
            None => format!("https://andygauge.github.io/{}/", self.slug),
        }
    }

    /// Where the QR is written, relative to the output directory.
    pub fn qr_path(&self) -> String {
        format!("/img/qr/{}.svg", self.slug)
    }
}

/// Parse and validate `_data/books.yml`.
pub fn parse(value: &serde_yaml::Value) -> Result<Vec<Book>> {
    let books: Vec<Book> = serde_yaml::from_value(value.clone()).context("_data/books.yml")?;
    let mut seen = HashSet::new();
    for book in &books {
        let what = || format!("_data/books.yml: {:?}", book.title);
        if book.title.trim().is_empty() || book.category.trim().is_empty() || book.description.trim().is_empty() {
            bail!("{}: title, category and description must not be empty", what());
        }
        if book.slug.is_empty()
            || !book.slug.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            bail!("{}: slug {:?} must be a GitHub repo name", what(), book.slug);
        }
        if let Some(url) = &book.url
            && (!url.starts_with("https://") || url.contains(char::is_whitespace))
        {
            bail!("{}: url {url:?} must be an https:// URL", what());
        }
        if !seen.insert(book.slug.as_str()) {
            bail!("{}: duplicate slug {:?}", what(), book.slug);
        }
    }
    Ok(books)
}

/// QR code for `url` as SVG, with high error correction so it survives being
/// printed small or dimmed.
pub fn qr_svg(url: &str) -> Result<String> {
    let code = QrCode::with_error_correction_level(url.as_bytes(), EcLevel::H)
        .map_err(|e| anyhow::anyhow!("encoding {url} as a QR code: {e:?}"))?;
    Ok(code
        .render::<svg::Color>()
        .min_dimensions(200, 200)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .build())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_qr_decodes_to_the_book_url() {
        let book = Book {
            title: "Reviewing Rust".into(),
            slug: "rust-reviewing-rust".into(),
            url: None,
            category: "Engineering".into(),
            kind: None,
            description: "x".into(),
        };
        // Same encoder and settings as `qr_svg`, rasterized so a decoder can read it back.
        let code = QrCode::with_error_correction_level(book.url().as_bytes(), EcLevel::H).unwrap();
        let image = code.render::<image::Luma<u8>>().min_dimensions(200, 200).build();
        let mut grid = rqrr::PreparedImage::prepare(image);
        let (_, content) = grid.detect_grids()[0].decode().unwrap();
        assert_eq!(content, "https://andygauge.github.io/rust-reviewing-rust/");
        assert!(qr_svg(&book.url()).unwrap().starts_with("<?xml"));
    }

    #[test]
    fn rejects_unknown_fields_and_duplicates() {
        let stale = serde_yaml::from_str("- {title: A, slug: a, category: C, description: D, qr: /x.svg}").unwrap();
        assert!(parse(&stale).is_err());
        let dup = serde_yaml::from_str(
            "- {title: A, slug: a, category: C, description: D}\n- {title: B, slug: a, category: C, description: D}",
        )
        .unwrap();
        assert!(parse(&dup).is_err());
        let bad_slug = serde_yaml::from_str("- {title: A, slug: 'a b', category: C, description: D}").unwrap();
        assert!(parse(&bad_slug).is_err());
        let http = serde_yaml::from_str("- {title: A, slug: a, url: 'http://a.com', category: C, description: D}").unwrap();
        assert!(parse(&http).is_err());
    }
}
