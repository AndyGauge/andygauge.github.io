//! Reading the source tree: `_config.yml`, `_data/`, `_posts/`, `_layouts/`,
//! `_includes/`, and every other file with YAML front matter.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone};
use serde_yaml::{Mapping, Value};
use walkdir::WalkDir;

/// Files at the repo root that are never part of the site, on top of anything
/// starting with `_` or `.` and the `exclude:` list in `_config.yml`.
const ALWAYS_EXCLUDED: &[&str] = &["target", "crates", "node_modules", "Cargo.toml", "Cargo.lock"];

/// Extensions worth checking for front matter. Everything else is copied as-is.
const TEMPLATED_EXTENSIONS: &[&str] = &["html", "md", "xml", "json", "txt"];

pub struct Site {
    pub config: Value,
    pub data: BTreeMap<String, Value>,
    pub layouts: BTreeMap<String, String>,
    pub includes: BTreeMap<String, String>,
    /// Newest first, like `site.posts` in Jekyll.
    pub posts: Vec<Post>,
    pub pages: Vec<Page>,
    pub static_files: Vec<PathBuf>,
}

pub struct Post {
    /// File stem, e.g. `2026-10-03-comprehensive-sentinel-tests`.
    pub id: String,
    pub url: String,
    pub date: DateTime<FixedOffset>,
    pub title: String,
    /// First category as written (display), e.g. `Microsoft`.
    pub category: String,
    pub categories: Vec<String>,
    pub tags: Vec<String>,
    pub front: Mapping,
    pub body: String,
}

pub struct Page {
    /// Path relative to the site root, e.g. `blog/index.html`.
    pub path: PathBuf,
    pub url: String,
    pub front: Mapping,
    pub body: String,
}

impl Page {
    pub fn layout(&self) -> Option<&str> {
        self.front.get("layout").and_then(Value::as_str).filter(|l| *l != "null")
    }

    /// Where the rendered page is written, relative to the output directory.
    pub fn output_path(&self) -> PathBuf {
        if self.path.extension().is_some_and(|e| e == "md") {
            self.path.with_extension("html")
        } else {
            self.path.clone()
        }
    }
}

/// Split `---\n<yaml>\n---\n<body>`. CRLF files are normalized first.
pub fn split_front_matter(text: &str) -> Result<Option<(Mapping, String)>> {
    let text = text.replace("\r\n", "\n");
    let Some(rest) = text.strip_prefix("---\n") else {
        return Ok(None);
    };
    let (yaml, body) = match rest.strip_prefix("---") {
        Some(after) => ("", after),
        None => {
            let end = rest.find("\n---").context("unterminated front matter")?;
            (&rest[..end], &rest[end + 4..])
        }
    };
    let body = body.strip_prefix('\n').unwrap_or(body);
    let front = match serde_yaml::from_str::<Value>(yaml)? {
        Value::Mapping(m) => m,
        Value::Null => Mapping::new(),
        other => bail!("front matter is not a mapping: {other:?}"),
    };
    Ok(Some((front, body.to_string())))
}

fn str_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(s)) => s.split_whitespace().map(str::to_string).collect(),
        Some(Value::Sequence(items)) => items
            .iter()
            .filter_map(|v| match v {
                Value::String(s) => Some(s.trim().to_string()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Front matter `date:` (e.g. `2025-01-15 10:00:00 -0800`) or the file-name date at midnight UTC.
fn post_date(front: &Mapping, file_date: NaiveDate) -> Result<DateTime<FixedOffset>> {
    if let Some(Value::String(s)) = front.get("date") {
        for fmt in ["%Y-%m-%d %H:%M:%S %z", "%Y-%m-%dT%H:%M:%S%:z"] {
            if let Ok(d) = DateTime::parse_from_str(s, fmt) {
                return Ok(d);
            }
        }
        bail!("unrecognized date {s:?}");
    }
    let midnight = file_date.and_hms_opt(0, 0, 0).expect("valid time");
    Ok(FixedOffset::east_opt(0).unwrap().from_local_datetime(&midnight).unwrap())
}

impl Post {
    pub fn layout(&self) -> &str {
        self.front.get("layout").and_then(Value::as_str).unwrap_or("post")
    }

    fn load(path: &Path) -> Result<Post> {
        let id = path.file_stem().unwrap().to_string_lossy().to_string();
        let (Some(date), Some(slug)) = (id.get(..10), id.get(11..)) else {
            bail!("post file name must be YYYY-MM-DD-slug.md");
        };
        let file_date = NaiveDate::parse_from_str(date, "%Y-%m-%d")?;
        let text = fs::read_to_string(path)?;
        let (front, body) = split_front_matter(&text)?.context("post has no front matter")?;
        let date = post_date(&front, file_date)?;

        let mut categories = str_list(front.get("categories"));
        categories.extend(str_list(front.get("category")));
        let tags = str_list(front.get("tags"));
        let title = front.get("title").and_then(Value::as_str).unwrap_or(slug).to_string();

        // Jekyll's default permalink: /:categories/:year/:month/:day/:title.html
        let url = match front.get("permalink").and_then(Value::as_str) {
            Some(p) if Path::new(p).extension().is_none() && !p.ends_with('/') => format!("{p}.html"),
            Some(p) => p.to_string(),
            None => {
                let mut url = String::new();
                for c in &categories {
                    url.push('/');
                    url.push_str(&c.to_lowercase());
                }
                format!("{url}/{}/{slug}.html", date.format("%Y/%m/%d"))
            }
        };

        Ok(Post {
            category: categories.first().cloned().unwrap_or_default(),
            id,
            url,
            date,
            title,
            categories,
            tags,
            front,
            body,
        })
    }
}

impl Site {
    pub fn load(root: &Path) -> Result<Site> {
        let config: Value = serde_yaml::from_str(&fs::read_to_string(root.join("_config.yml"))?)
            .context("_config.yml")?;
        let mut excluded: Vec<String> = ALWAYS_EXCLUDED.iter().map(|s| s.to_string()).collect();
        excluded.extend(str_list(config.get("exclude")));

        let mut data = BTreeMap::new();
        for (name, path) in files_in(&root.join("_data"), &["yml", "yaml"])? {
            let value = serde_yaml::from_str(&fs::read_to_string(&path)?)
                .with_context(|| path.display().to_string())?;
            data.insert(name, value);
        }

        let mut layouts = BTreeMap::new();
        for (name, path) in files_in(&root.join("_layouts"), &["html"])? {
            let text = fs::read_to_string(&path)?;
            let body = match split_front_matter(&text)? {
                Some((_, body)) => body,
                None => text.replace("\r\n", "\n"),
            };
            layouts.insert(name, body);
        }

        let mut includes = BTreeMap::new();
        for entry in fs::read_dir(root.join("_includes"))? {
            let path = entry?.path();
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            includes.insert(name, fs::read_to_string(&path)?);
        }

        // Posts and the rest of the tree are independent; read them side by side.
        let (posts, rest) = rayon::join(
            || -> Result<Vec<Post>> {
                let mut posts = files_in(&root.join("_posts"), &["md", "markdown"])?
                    .par_iter()
                    .map(|(_, path)| Post::load(path).with_context(|| path.display().to_string()))
                    .collect::<Result<Vec<_>>>()?;
                posts.sort_by(|a, b| b.date.cmp(&a.date).then_with(|| b.id.cmp(&a.id)));
                Ok(posts)
            },
            || Site::pages_and_static_files(root, &excluded),
        );
        let (posts, (pages, static_files)) = (posts?, rest?);

        Ok(Site { config, data, layouts, includes, posts, pages, static_files })
    }

    /// Every other file in the tree: a page if it has front matter, else a static file.
    fn pages_and_static_files(root: &Path, excluded: &[String]) -> Result<(Vec<Page>, Vec<PathBuf>)> {
        let mut pages = Vec::new();
        let mut static_files = Vec::new();
        let walker = WalkDir::new(root).min_depth(1).sort_by_file_name().into_iter();
        for entry in walker.filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            let top_level = e.depth() == 1;
            !(name.starts_with('_') || name.starts_with('.') || (top_level && excluded.iter().any(|x| *x == name)))
        }) {
            let entry = entry?;
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry.path().strip_prefix(root)?.to_path_buf();
            let templated = rel
                .extension()
                .is_some_and(|e| TEMPLATED_EXTENSIONS.contains(&e.to_string_lossy().as_ref()));
            let parsed = if templated {
                split_front_matter(&fs::read_to_string(entry.path())?)
                    .with_context(|| rel.display().to_string())?
            } else {
                None
            };
            match parsed {
                Some((front, body)) => {
                    let mut page = Page { url: String::new(), path: rel, front, body };
                    page.url = url_for(&page.output_path());
                    pages.push(page);
                }
                None => static_files.push(rel),
            }
        }
        Ok((pages, static_files))
    }
}

/// `blog/index.html` -> `/blog/`, `feed.xml` -> `/feed.xml`.
pub fn url_for(rel: &Path) -> String {
    let s = rel.to_string_lossy().replace('\\', "/");
    match s.strip_suffix("index.html") {
        Some(dir) => format!("/{dir}"),
        None => format!("/{s}"),
    }
}

/// `(stem, path)` for each file in `dir` with one of `exts`, sorted by name.
fn files_in(dir: &Path, exts: &[&str]) -> Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| dir.display().to_string())? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| exts.contains(&e.to_string_lossy().as_ref())) {
            out.push((path.file_stem().unwrap().to_string_lossy().to_string(), path));
        }
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_crlf_and_empty() {
        let (front, body) = split_front_matter("---\r\ntitle: x\r\n---\r\nbody\r\n").unwrap().unwrap();
        assert_eq!(front.get("title").unwrap().as_str(), Some("x"));
        assert_eq!(body, "body\n");
        let (front, body) = split_front_matter("---\n---\n<rss/>\n").unwrap().unwrap();
        assert!(front.is_empty());
        assert_eq!(body, "<rss/>\n");
        assert!(split_front_matter("<p>plain</p>").unwrap().is_none());
    }

    #[test]
    fn urls() {
        assert_eq!(url_for(Path::new("index.html")), "/");
        assert_eq!(url_for(Path::new("blog/index.html")), "/blog/");
        assert_eq!(url_for(Path::new("feed.xml")), "/feed.xml");
    }
}
