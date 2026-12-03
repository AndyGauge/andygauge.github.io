//! Render the loaded [`Site`] into an output directory.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use liquid::model::{DateTime, Object, Value};
use liquid::ObjectView;
use rayon::prelude::*;
use regex::Regex;

use crate::content::{Page, Post, Site};
use crate::{a11y, books, liquid_ext, markdown, memo, og};

pub struct Options {
    pub out: PathBuf,
    /// Compile `crates/canvas` to wasm and run wasm-bindgen into `<out>/pkg/`.
    pub wasm: bool,
}

pub struct Report {
    pub posts: usize,
    pub pages: usize,
    pub tags: usize,
    pub files: usize,
    /// Wall time of each build phase, in order.
    pub phases: Vec<(&'static str, Duration)>,
}

/// Records how long each phase of the build takes (`site build --timings`, `site bench`).
struct Phases {
    last: Instant,
    done: Vec<(&'static str, Duration)>,
}

impl Phases {
    fn start() -> Phases {
        Phases { last: Instant::now(), done: Vec::new() }
    }

    fn lap(&mut self, name: &'static str) {
        let now = Instant::now();
        self.done.push((name, now - self.last));
        self.last = now;
    }
}

pub fn build(root: &Path, opts: &Options) -> Result<Report> {
    let mut phases = Phases::start();
    let mut site = Site::load(root)?;
    let bodies: Vec<String> = site.posts.iter().map(|p| jekyll_highlight_to_fences(&p.body)).collect();
    let memo_file = root.join("target/site-cache/memo.bin");
    memo::load(&memo_file);
    markdown::warm_up(bodies.iter().map(String::as_str));
    // A relative --out is under the site root, as `serve` expects, not the working directory.
    let out_dir = root.join(&opts.out);
    let out = Output::new(&out_dir)?;
    phases.lap("load");

    let mut partials = liquid_ext::ParallelCompiler::default();
    for (name, src) in &site.includes {
        partials.add(name.as_str(), src.as_str());
    }
    let post_urls: HashMap<String, String> =
        site.posts.iter().map(|p| (p.id.clone(), p.url.clone())).collect();
    let parser = liquid_ext::parser(Arc::new(post_urls), partials)?;

    let layouts = site
        .layouts
        .par_iter()
        .map(|(name, src)| Ok((name.as_str(), parser.parse(src).with_context(|| format!("_layouts/{name}.html"))?)))
        .collect::<Result<HashMap<_, _>>>()?;
    let render_layout = |name: &str, globals: &Globals| -> Result<String> {
        let layout = layouts.get(name).with_context(|| format!("no layout named {name:?}"))?;
        layout.render(globals).with_context(|| format!("rendering layout {name:?}"))
    };
    phases.lap("templates");

    // Booklog: validate, and give templates `url` and `qr`. The QR files
    // themselves are drawn alongside the post bodies below.
    let book_list = match site.data.get("books") {
        Some(value) => books::parse(value)?,
        None => Vec::new(),
    };
    if site.data.contains_key("books") {
        let enriched = book_list
            .iter()
            .map(|book| {
                let mut entry = value_mapping(&book.url(), &book.qr_path());
                if let serde_yaml::Value::Mapping(original) = serde_yaml::to_value(book_fields(book))? {
                    entry.extend(original);
                }
                Ok(serde_yaml::Value::Mapping(entry))
            })
            .collect::<Result<Vec<_>>>()?;
        site.data.insert("books".into(), serde_yaml::Value::Sequence(enriched));
    }

    // Config without posts: what a post body's own Liquid sees.
    let config = yaml(&site.config);
    let mut base_site = match config {
        Value::Object(o) => o,
        _ => Object::new(),
    };
    base_site.insert("time".into(), Value::scalar(DateTime::now()));
    base_site.insert(
        "data".into(),
        Value::Object(site.data.iter().map(|(k, v)| (k.clone().into(), yaml(v))).collect()),
    );

    // Link-preview cards: one per post, plus the site card every other page uses.
    let config = |key: &str| site.config.get(key).and_then(|v| v.as_str()).unwrap_or("");
    let host = config("url").trim_start_matches("https://").trim_start_matches("http://");
    let mut cards = vec![(og::SITE_CARD.to_string(), config("title"), config("description").to_string(), "")];
    cards.extend(site.posts.iter().map(|post| (og::path_for(&post.url), post.title.as_str(), card_byline(post), config("title"))));

    // Pass 1: post bodies. Liquid first (post_url, highlight), then Markdown.
    // QR codes and cards are independent of them, so they render alongside.
    let ((qr_codes, og_cards), post_objects) = rayon::join(
        || {
            rayon::join(
                || {
                    book_list.par_iter().try_for_each(|book| {
                        let url = book.url();
                        out.write(&book.qr_path(), &memo::try_get_or_insert("qr", &url, || books::qr_svg(&url))?)
                    })
                },
                || {
                    // A card is only rendered when its text changed or its file is gone:
                    // the memo records each card's PNG size, and the file in the output is the cache.
                    cards.par_iter().try_for_each(|(path, title, byline, brand)| {
                        let card = og::Card { title, byline, host, brand };
                        let mut rendered = false;
                        let size = memo::try_get_or_insert("og", &og::key(&card), || {
                            let png = og::png(&card)?;
                            out.write_bytes(path, &png)?;
                            rendered = true;
                            Ok(png.len().to_string())
                        })?;
                        if rendered {
                            Ok(())
                        } else if out.existing_len(path) == size.parse().ok() {
                            out.keep(path)
                        } else {
                            out.write_bytes(path, &og::png(&card)?)
                        }
                    })
                },
            )
        },
        || {
            site.posts
                .par_iter()
                .zip(&bodies)
                .map(|(post, body)| {
                    if !has_liquid(body) {
                        return Ok(post_object(post, markdown::render(body)));
                    }
                    let globals = liquid::object!({ "site": base_site.clone(), "page": yaml_map(&post.front) });
                    let body = parser
                        .parse(body)
                        .and_then(|t| t.render(&globals))
                        .with_context(|| format!("_posts/{}.md", post.id))?;
                    Ok(post_object(post, markdown::render(&body)))
                })
                .collect::<Result<Vec<_>>>()
        },
    );
    qr_codes?;
    og_cards.context("rendering link-preview cards")?;
    let post_objects = post_objects?;
    phases.lap("post bodies + QR");

    let mut site_obj = base_site.clone();
    site_obj.insert("posts".into(), Value::Array(post_objects.iter().cloned().map(Value::Object).collect()));
    site_obj.insert(
        "pages".into(),
        Value::Array(site.pages.iter().map(|p| Value::Object(page_object(p))).collect()),
    );
    let site_value = Value::Object(site_obj);

    // Pass 2: every output page, in one parallel batch: posts into their layout,
    // pages (the paginated index once per page), and a page per tag.
    enum Job<'a> {
        Post(usize),
        Page(&'a Page, Option<usize>),
        Tag(&'a str),
    }
    let paginate = site.config.get("paginate").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let paginate_path = site.config.get("paginate_path").and_then(|v| v.as_str()).unwrap_or("page:num/");
    let paginated_index = PathBuf::from(paginate_path.split("page:num").next().unwrap_or("")).join("index.html");
    let chunks: Vec<_> = post_objects.chunks(paginate.max(1)).collect();
    let tags: BTreeSet<&str> = site.posts.iter().flat_map(|p| p.tags.iter().map(String::as_str)).collect();

    let mut jobs: Vec<Job> = (0..site.posts.len()).map(Job::Post).collect();
    for page in &site.pages {
        if paginate > 0 && page.path == paginated_index {
            jobs.extend((1..=chunks.len()).map(|num| Job::Page(page, Some(num))));
        } else {
            jobs.push(Job::Page(page, None));
        }
    }
    let page_count = jobs.len() - site.posts.len();
    if layouts.contains_key("tag") {
        jobs.extend(tags.iter().map(|tag| Job::Tag(tag)));
    }

    jobs.par_iter().try_for_each(|job| -> Result<()> {
        match *job {
            Job::Post(i) => {
                let post = &site.posts[i];
                let mut page = post_objects[i].clone();
                let link = |p: &Post| Value::Object(liquid::object!({ "url": p.url, "title": p.title }));
                page.insert("next".into(), i.checked_sub(1).map(|j| link(&site.posts[j])).unwrap_or(Value::Nil));
                page.insert("previous".into(), site.posts.get(i + 1).map(link).unwrap_or(Value::Nil));
                let content = page.get("content").cloned().unwrap_or(Value::Nil);
                let globals = Globals { site: &site_value, page: &page, content: Some(&content), paginator: None };
                out.write(&post.url, &render_layout(post.layout(), &globals).with_context(|| post.id.clone())?)
            }
            Job::Page(page, None) => {
                let html = render_page(&parser, page, page_object(page), &site_value, None, &render_layout)?;
                out.write(&format!("/{}", page.output_path().display()), &html)
            }
            Job::Page(page, Some(num)) => {
                let total = chunks.len();
                let path_for = |k: usize| {
                    if k == 1 { page.url.clone() } else { format!("/{}", paginate_path.replace(":num", &k.to_string())) }
                };
                let page_nav = |k: Option<usize>| match k {
                    Some(k) => (Value::scalar(k as i64), Value::scalar(path_for(k))),
                    None => (Value::Nil, Value::Nil),
                };
                let (prev, prev_path) = page_nav((num > 1).then(|| num - 1));
                let (next, next_path) = page_nav((num < total).then(|| num + 1));
                // Built by hand: `object!` would serialize (and so stringify the dates of) every post.
                let paginator: Object = [
                    ("page", Value::scalar(num as i64)),
                    ("per_page", Value::scalar(paginate as i64)),
                    ("total_pages", Value::scalar(total as i64)),
                    ("total_posts", Value::scalar(post_objects.len() as i64)),
                    ("posts", Value::Array(chunks[num - 1].iter().cloned().map(Value::Object).collect())),
                    ("previous_page", prev),
                    ("previous_page_path", prev_path),
                    ("next_page", next),
                    ("next_page_path", next_path),
                ]
                .into_iter()
                .map(|(k, v)| (k.into(), v))
                .collect();
                let mut page_obj = page_object(page);
                page_obj.insert("url".into(), Value::scalar(path_for(num)));
                let html = render_page(&parser, page, page_obj, &site_value, Some(paginator), &render_layout)?;
                out.write(&format!("{}index.html", path_for(num)), &html)
            }
            Job::Tag(tag) => {
                let url = format!("/tags/{tag}.html");
                let page = liquid::object!({ "title": tag, "tag": tag, "url": url, "layout": "tag" });
                let content = Value::scalar("");
                let globals = Globals { site: &site_value, page: &page, content: Some(&content), paginator: None };
                out.write(&url, &render_layout("tag", &globals)?)
            }
        }
    })?;
    phases.lap("render pages");
    memo::save(&memo_file).context("saving target/site-cache/memo.bin")?;

    site.static_files.par_iter().try_for_each(|rel| out.copy(&root.join(rel), rel))?;
    let site_css = fs::read_to_string(root.join("css/site.css")).context("css/site.css")?;
    out.write("/css/syntax.css", &markdown::syntax_css(&site_css)?)?;
    phases.lap("static + syntax.css");

    if opts.wasm {
        build_canvas(root, &out_dir.join("pkg"))?;
        phases.lap("wasm");
    }
    out.prune()?;
    phases.lap("prune stale");
    out.check_references()?;
    phases.lap("link check");
    a11y::check(&out_dir)?;
    a11y::check_pages(&out.pages.lock().unwrap())?;
    phases.lap("a11y check");

    Ok(Report {
        posts: site.posts.len(),
        pages: page_count,
        tags: tags.len(),
        files: site.static_files.len(),
        phases: phases.done,
    })
}

/// The output directory. Rather than wiping it first, the build overwrites what
/// it produces and then [`Output::prune`]s whatever it didn't, so unchanged
/// static files aren't copied again and a rebuild never serves an empty site.
/// What was there before is listed on a background thread while the build runs.
struct Output {
    dir: PathBuf,
    previous: Mutex<Option<mpsc::Receiver<Result<Listing>>>>,
    written: Mutex<HashSet<PathBuf>>,
    /// Directories known to exist, so each is created at most once per build.
    dirs: Mutex<HashSet<PathBuf>>,
    /// `(page, target)` for every root-relative `src`/`href`, collected as pages are written.
    links: Mutex<Vec<(PathBuf, String)>>,
    /// The accessibility lint of every HTML page, keyed by output path (`blog/index.html`).
    pages: Mutex<HashMap<String, a11y::PageAudit>>,
}

impl Output {
    fn new(dir: &Path) -> Result<Output> {
        fs::create_dir_all(dir).with_context(|| dir.display().to_string())?;
        let (tx, rx) = mpsc::channel();
        let listing = dir.to_path_buf();
        rayon::spawn(move || {
            let _ = tx.send(list_files(&listing));
        });
        Ok(Output {
            dir: dir.to_path_buf(),
            previous: Mutex::new(Some(rx)),
            written: Mutex::default(),
            dirs: Mutex::default(),
            links: Mutex::default(),
            pages: Mutex::default(),
        })
    }

    fn claim(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent()
            && !self.dirs.lock().unwrap().contains(parent)
        {
            fs::create_dir_all(parent)?;
            self.dirs.lock().unwrap().insert(parent.to_path_buf());
        }
        self.written.lock().unwrap().insert(path.to_path_buf());
        Ok(())
    }

    /// Keep the file already at site URL `url`, as if this build had written it.
    fn keep(&self, url: &str) -> Result<()> {
        self.claim(&self.dir.join(url.trim_start_matches('/')))
    }

    /// Size of the file at site URL `url` before this build, if there was one.
    fn existing_len(&self, url: &str) -> Option<u64> {
        fs::metadata(self.dir.join(url.trim_start_matches('/'))).ok().map(|m| m.len())
    }

    /// Write binary `contents` (an image) at site URL `url`.
    fn write_bytes(&self, url: &str, contents: &[u8]) -> Result<()> {
        let path = self.dir.join(url.trim_start_matches('/'));
        self.claim(&path)?;
        fs::write(&path, contents).with_context(|| path.display().to_string())
    }

    /// Write `contents` at site URL `url` (a leading `/` is stripped).
    fn write(&self, url: &str, contents: &str) -> Result<()> {
        let path = self.dir.join(url.trim_start_matches('/'));
        self.claim(&path)?;
        self.scan_links(&path, contents);
        fs::write(&path, contents).with_context(|| path.display().to_string())
    }

    /// Copy a static file. Each copy is stamped with its source's mtime, so one
    /// whose size and mtime still match exactly is already up to date.
    fn copy(&self, src: &Path, rel: &Path) -> Result<()> {
        let dest = self.dir.join(rel);
        self.claim(&dest)?;
        let from = fs::metadata(src)?;
        let mtime = from.modified()?;
        let fresh = fs::metadata(&dest).is_ok_and(|to| to.len() == from.len() && to.modified().ok() == Some(mtime));
        if !fresh {
            fs::copy(src, &dest).with_context(|| rel.display().to_string())?;
            fs::File::options().write(true).open(&dest)?.set_modified(mtime)?;
        }
        if dest.extension().is_some_and(|e| e == "html") {
            self.scan_links(&dest, &fs::read_to_string(src)?);
        }
        Ok(())
    }

    fn scan_links(&self, path: &Path, contents: &str) {
        static RE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r##"(?:src|href)="(/[^/"#?][^"#?]*|/)(?:[#?][^"]*)?""##).unwrap());
        // Preview images are absolute URLs, but they must exist here all the same.
        static OG_IMAGE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"property="og:image" content="https?://[^/"]+(/[^"]*)""#).unwrap());
        if path.extension().is_none_or(|e| e != "html") {
            return;
        }
        let found: Vec<_> = RE
            .captures_iter(contents)
            .chain(OG_IMAGE.captures_iter(contents))
            .map(|c| (path.to_path_buf(), c[1].to_string()))
            .collect();
        self.links.lock().unwrap().extend(found);
        let rel = path.strip_prefix(&self.dir).unwrap_or(path).to_string_lossy().into_owned();
        self.pages.lock().unwrap().insert(rel, a11y::audit_page(contents));
    }

    /// Fail the build if any page points at a local file that isn't in the output:
    /// every `src="/..."` and `href="/..."` must resolve the way GitHub Pages would.
    /// Targets resolve against what this build wrote, plus the compiled canvas in `pkg/`.
    fn check_references(&self) -> Result<()> {
        let written = self.written.lock().unwrap();
        let pkg = self.dir.join("pkg");
        let exists = |p: &Path| written.contains(p) || (p.starts_with(&pkg) && p.is_file());
        let mut broken: Vec<String> = self
            .links
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, target)| {
                let path = self.dir.join(target.trim_start_matches('/'));
                let found = if target.ends_with('/') {
                    exists(&path.join("index.html"))
                } else {
                    exists(&path) || exists(&path.with_extension("html"))
                };
                !found
            })
            .map(|(page, target)| {
                let page = page.strip_prefix(&self.dir).unwrap_or(page).display();
                format!("  {page} -> {target}")
            })
            .collect();
        if !broken.is_empty() {
            broken.sort();
            broken.dedup();
            bail!("{} broken local reference(s):\n{}", broken.len(), broken.join("\n"));
        }
        Ok(())
    }

    /// Delete everything this build didn't write, apart from the compiled canvas in `pkg/`.
    fn prune(&self) -> Result<()> {
        let Some(previous) = self.previous.lock().unwrap().take() else { return Ok(()) };
        let (files, dirs) = previous.recv().context("listing the output directory")??;
        let written = self.written.lock().unwrap();
        let pkg = self.dir.join("pkg");
        let mut emptied = HashSet::new();
        for path in files.iter().filter(|p| !p.starts_with(&pkg) && !written.contains(*p)) {
            fs::remove_file(path).with_context(|| format!("removing stale {}", path.display()))?;
            emptied.extend(path.ancestors().skip(1).take_while(|d| *d != self.dir).map(Path::to_path_buf));
        }
        // Deepest first, so a directory emptied by the pass above goes too.
        // Only directories that lost a file can have become empty.
        for dir in dirs.iter().rev().filter(|d| emptied.contains(*d)) {
            let _ = fs::remove_dir(dir);
        }
        Ok(())
    }
}

fn value_mapping(url: &str, qr: &str) -> serde_yaml::Mapping {
    let mut m = serde_yaml::Mapping::new();
    m.insert("url".into(), url.into());
    m.insert("qr".into(), qr.into());
    m
}

fn book_fields(book: &books::Book) -> serde_yaml::Mapping {
    let mut m = serde_yaml::Mapping::new();
    m.insert("title".into(), book.title.as_str().into());
    m.insert("slug".into(), book.slug.as_str().into());
    m.insert("category".into(), book.category.as_str().into());
    m.insert("description".into(), book.description.as_str().into());
    if let Some(kind) = &book.kind {
        m.insert("kind".into(), kind.as_str().into());
    }
    m
}

/// Every file, and every directory (parents first), under a directory.
type Listing = (Vec<PathBuf>, Vec<PathBuf>);

fn list_files(dir: &Path) -> Result<Listing> {
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for entry in walkdir::WalkDir::new(dir).min_depth(1) {
        let entry = entry?;
        if entry.file_type().is_dir() {
            dirs.push(entry.into_path());
        } else {
            files.push(entry.into_path());
        }
    }
    Ok((files, dirs))
}

/// Whether a template has anything for Liquid to do. Most posts and some large
/// pages don't, and parsing a whole document just to get it back is not cheap.
fn has_liquid(source: &str) -> bool {
    source.contains("{{") || source.contains("{%")
}

fn render_page(
    parser: &liquid::Parser,
    page: &Page,
    page_obj: Object,
    site: &Value,
    paginator: Option<Object>,
    render_layout: &dyn Fn(&str, &Globals) -> Result<String>,
) -> Result<String> {
    let name = page.path.display().to_string();
    let globals = Globals { site, page: &page_obj, content: None, paginator: paginator.as_ref() };
    let mut content = if has_liquid(&page.body) {
        parser.parse(&page.body).and_then(|t| t.render(&globals)).with_context(|| name.clone())?
    } else {
        page.body.clone()
    };
    if page.path.extension().is_some_and(|e| e == "md") {
        content = markdown::render(&content);
    }
    match page.layout() {
        Some(layout) => {
            let content = Value::scalar(content);
            render_layout(layout, &Globals { content: Some(&content), ..globals }).with_context(|| name)
        }
        None => Ok(content),
    }
}

/// What a template sees. It borrows the site object rather than holding a copy:
/// building an `Object` per render (or worse, `object!`, which serializes its
/// arguments) copied every post's HTML for every page.
#[derive(Debug, Clone, Copy, ObjectView, liquid_core::ValueView)]
struct Globals<'a> {
    site: &'a Value,
    page: &'a Object,
    content: Option<&'a Value>,
    paginator: Option<&'a Object>,
}

/// A post's summary for search results and link previews: its `description`
/// front matter, else its excerpt as plain text, cut at 30 words.
fn description(post: &Post, excerpt_html: &str) -> String {
    if let Some(d) = post.front.get("description").and_then(|v| v.as_str()) {
        return d.to_string();
    }
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*>").unwrap());
    let text = TAG.replace_all(excerpt_html, "");
    let text = text.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'");
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() <= 30 { words.join(" ") } else { format!("{}…", words[..30].join(" ")) }
}

/// The line under a post's title on its preview card: `1 Dec 2026 · #rust #webgpu #wasm`.
/// Year tags are left off, since the date already says it.
fn card_byline(post: &Post) -> String {
    let tags: Vec<String> = post
        .tags
        .iter()
        .filter(|t| !(t.len() == 4 && t.bytes().all(|b| b.is_ascii_digit())))
        .take(3)
        .map(|t| format!("#{t}"))
        .collect();
    let date = post.date.format("%-d %b %Y").to_string();
    if tags.is_empty() { date } else { format!("{date} · {}", tags.join(" ")) }
}

fn post_object(post: &Post, content: String) -> Object {
    let mut obj = yaml_map(&post.front);
    let excerpt = match post.front.get("excerpt").and_then(|v| v.as_str()) {
        Some(e) => e.to_string(),
        None => markdown::first_paragraph(&content),
    };
    let date = DateTime::from_str(&post.date.format("%Y-%m-%d %H:%M:%S %z").to_string())
        .expect("chrono output is a format liquid parses");
    obj.extend(liquid::object!({
        "id": post.id,
        "layout": post.layout(),
        "url": post.url,
        "title": post.title,
        "category": post.category,
        "categories": post.categories,
        "tags": post.tags,
        "excerpt": excerpt,
        "og_image": og::path_for(&post.url),
        "description": description(post, &excerpt),
        "content": content,
    }));
    // Not through `object!`, which serializes a DateTime to a string: then every
    // date filter would parse it back, and liquid compiles a regex per parse.
    obj.insert("date".into(), Value::scalar(date));
    obj
}

fn page_object(page: &Page) -> Object {
    let mut obj = yaml_map(&page.front);
    obj.insert("url".into(), Value::scalar(page.url.clone()));
    obj.insert("layout".into(), page.layout().map(|l| Value::scalar(l.to_string())).unwrap_or(Value::Nil));
    obj.insert("path".into(), Value::scalar(page.path.display().to_string()));
    obj
}

fn yaml(value: &serde_yaml::Value) -> Value {
    liquid::model::to_value(value).expect("YAML converts to Liquid")
}

fn yaml_map(map: &serde_yaml::Mapping) -> Object {
    match yaml(&serde_yaml::Value::Mapping(map.clone())) {
        Value::Object(o) => o,
        _ => Object::new(),
    }
}

/// `{% highlight ruby %}...{% endhighlight %}` -> a fenced block, so it goes
/// through the same highlighter as everything else.
fn jekyll_highlight_to_fences(body: &str) -> String {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?s)\{%\s*highlight\s+(\w+)\s*%\}\n?(.*?)\n?\{%\s*endhighlight\s*%\}").unwrap()
    });
    RE.replace_all(body, "```$1\n$2\n```").into_owned()
}

/// Compile `crates/canvas` to wasm and generate its JS bindings into `pkg`,
/// skipping each step when its output is already newer than its inputs (as
/// `serve` does). Asking cargo costs ~80 ms even when there's nothing to do.
fn build_canvas(root: &Path, pkg: &Path) -> Result<()> {
    let wasm = root.join("target/wasm32-unknown-unknown/release/canvas.wasm");
    // Touched after every successful cargo run: when cargo finds nothing to do,
    // it leaves canvas.wasm's mtime alone, so that can't be the marker.
    let stamp = root.join("target/site-cache/canvas.stamp");
    let sources = [root.join("crates/canvas"), root.join("Cargo.toml"), root.join("Cargo.lock")];
    if !wasm.is_file() || !newer_than(&stamp, &sources) {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let status = match Command::new(cargo)
            .args(["build", "--release", "-p", "canvas", "--target", "wasm32-unknown-unknown"])
            .current_dir(root)
            .status()
        {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return prebuilt_canvas(pkg),
            status => status.context("running cargo for crates/canvas")?,
        };
        if !status.success() {
            bail!("crates/canvas failed to build");
        }
        fs::create_dir_all(stamp.parent().unwrap())?;
        fs::write(&stamp, "")?;
    }
    // The generator is an input too: wasm-bindgen is compiled into it.
    let generator = std::env::current_exe()?;
    let outputs = [pkg.join("canvas.js"), pkg.join("canvas_bg.wasm")];
    if outputs.iter().all(|out| newer_than(out, &[wasm.clone(), generator.clone()])) {
        return Ok(());
    }
    // In-process wasm-bindgen: no CLI to install, and the version is pinned to
    // match crates/canvas in both Cargo.toml files.
    wasm_bindgen_cli_support::Bindgen::new()
        .input_path(&wasm)
        .web(true)?
        .typescript(false)
        .omit_default_module_path(false)
        .generate(pkg)
        .context("wasm-bindgen")
}

/// No Rust on this machine: use the compiled canvas a release download
/// (`make install`) ships in pkg/ next to the binary.
fn prebuilt_canvas(pkg: &Path) -> Result<()> {
    let prebuilt = std::env::current_exe()?.parent().map(|dir| dir.join("pkg")).filter(|dir| dir.is_dir());
    let Some(prebuilt) = prebuilt else {
        bail!("cargo isn't installed and there's no prebuilt pkg/ beside this binary: install Rust, or build with --no-wasm");
    };
    fs::create_dir_all(pkg)?;
    for name in ["canvas.js", "canvas_bg.wasm"] {
        let (from, to) = (prebuilt.join(name), pkg.join(name));
        if !newer_than(&to, std::slice::from_ref(&from)) {
            fs::copy(&from, &to).with_context(|| from.display().to_string())?;
        }
    }
    Ok(())
}

/// Whether `output` exists and was modified after every file under `inputs`.
fn newer_than(output: &Path, inputs: &[PathBuf]) -> bool {
    let Ok(built) = fs::metadata(output).and_then(|m| m.modified()) else { return false };
    inputs.iter().flat_map(walkdir::WalkDir::new).all(|entry| {
        entry.ok().and_then(|e| e.metadata().ok()).and_then(|m| m.modified().ok()).is_some_and(|t| t < built)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_reference_check_catches_missing_files() {
        let dir = std::env::temp_dir().join(format!("site-refcheck-{}", std::process::id()));
        let ok = r#"<a href="/">x</a><a href="/#faq">x</a><a href="/blog/">x</a><img src="/a.svg"><a href="//cdn.example">x</a>"#;
        let site = |index: &str| {
            let out = Output::new(&dir).unwrap();
            out.write("/blog/index.html", "").unwrap();
            out.write("/a.svg", "").unwrap();
            out.write("/index.html", index).unwrap();
            out
        };
        assert!(site(ok).check_references().is_ok());

        let err = site(&format!(r#"{ok}<img src="/img/qr/missing.svg">"#)).check_references().unwrap_err().to_string();
        assert!(err.contains("index.html -> /img/qr/missing.svg"), "{err}");

        let preview = |path: &str| format!(r#"{ok}<meta property="og:image" content="https://andygauge.github.io{path}">"#);
        assert!(site(&preview("/a.svg")).check_references().is_ok());
        let err = site(&preview("/og/missing.png")).check_references().unwrap_err().to_string();
        assert!(err.contains("index.html -> /og/missing.png"), "{err}");

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn descriptions_fall_back_to_the_excerpt_as_plain_text() {
        let post = |front: &str| Post {
            id: "x".into(),
            url: "/x.html".into(),
            date: chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z").unwrap(),
            title: "x".into(),
            category: String::new(),
            categories: vec![],
            tags: vec!["2026".into(), "rust".into()],
            front: serde_yaml::from_str(front).unwrap(),
            body: String::new(),
        };
        let excerpt = "<p><strong>TL;DR:</strong> Fish &amp; chips,\n  <a href=\"/\">here</a>.</p>";
        assert_eq!(description(&post("title: x"), excerpt), "TL;DR: Fish & chips, here.");
        assert_eq!(description(&post("description: Mine."), excerpt), "Mine.");
        let long = format!("<p>{}</p>", "word ".repeat(40));
        assert!(description(&post("title: x"), &long).ends_with("word…"));
        assert_eq!(card_byline(&post("title: x")), "1 Dec 2026 · #rust", "the year tag is left off");
    }

    #[test]
    fn static_copies_follow_any_change_to_the_source() {
        let dir = std::env::temp_dir().join(format!("site-copy-{}", std::process::id()));
        let src = dir.join("src.txt");
        fs::create_dir_all(&dir).unwrap();
        let copy = || {
            let out = Output::new(&dir.join("out")).unwrap();
            out.copy(&src, Path::new("a.txt")).unwrap();
            fs::read_to_string(dir.join("out/a.txt")).unwrap()
        };
        fs::write(&src, "new").unwrap();
        assert_eq!(copy(), "new");
        // Same size, older mtime: a "newer than the source" rule would keep "new".
        fs::write(&src, "old").unwrap();
        fs::File::options().write(true).open(&src).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        assert_eq!(copy(), "old");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn highlight_blocks_become_fences() {
        let src = "a\n{% highlight ruby %}\nputs 1\n{% endhighlight %}\nb";
        assert_eq!(jekyll_highlight_to_fences(src), "a\n```ruby\nputs 1\n```\nb");
    }
}
