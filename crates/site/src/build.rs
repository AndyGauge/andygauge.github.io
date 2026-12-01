//! Render the loaded [`Site`] into an output directory.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, LazyLock};

use anyhow::{Context, Result, bail};
use liquid::model::{DateTime, Object, Value};
use liquid::partials::{EagerCompiler, InMemorySource};
use regex::Regex;

use crate::content::{Page, Post, Site};
use crate::{a11y, books, liquid_ext, markdown};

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
}

pub fn build(root: &Path, opts: &Options) -> Result<Report> {
    let mut site = Site::load(root)?;
    let out = &opts.out;
    clear_output(out, opts.wasm)?;

    let mut partials = EagerCompiler::<InMemorySource>::empty();
    for (name, src) in &site.includes {
        partials.add(name.as_str(), src.as_str());
    }
    let post_urls: HashMap<String, String> =
        site.posts.iter().map(|p| (p.id.clone(), p.url.clone())).collect();
    let parser = liquid_ext::parser(Arc::new(post_urls), partials)?;

    let mut layouts = HashMap::new();
    for (name, src) in &site.layouts {
        layouts.insert(name.as_str(), parser.parse(src).with_context(|| format!("_layouts/{name}.html"))?);
    }
    let render_layout = |name: &str, globals: &Object| -> Result<String> {
        let layout = layouts.get(name).with_context(|| format!("no layout named {name:?}"))?;
        layout.render(globals).with_context(|| format!("rendering layout {name:?}"))
    };

    // Booklog: validate, generate every QR, and give templates `url` and `qr`.
    if let Some(value) = site.data.get("books") {
        let entries = books::parse(value)?;
        let mut enriched = Vec::with_capacity(entries.len());
        for book in &entries {
            write(out, &book.qr_path(), &books::qr_svg(&book.url())?)?;
            let mut entry = value_mapping(&book.url(), &book.qr_path());
            if let serde_yaml::Value::Mapping(original) = serde_yaml::to_value(book_fields(book))? {
                entry.extend(original);
            }
            enriched.push(serde_yaml::Value::Mapping(entry));
        }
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

    // Pass 1: post bodies. Liquid first (post_url, highlight), then Markdown.
    let mut post_objects = Vec::with_capacity(site.posts.len());
    for post in &site.posts {
        let body = jekyll_highlight_to_fences(&post.body);
        let globals = liquid::object!({ "site": base_site.clone(), "page": yaml_map(&post.front) });
        let body = parser
            .parse(&body)
            .and_then(|t| t.render(&globals))
            .with_context(|| format!("_posts/{}.md", post.id))?;
        let html = markdown::render(&body);
        post_objects.push(post_object(post, html));
    }

    let mut site_obj = base_site.clone();
    site_obj.insert("posts".into(), Value::Array(post_objects.iter().cloned().map(Value::Object).collect()));
    site_obj.insert(
        "pages".into(),
        Value::Array(site.pages.iter().map(|p| Value::Object(page_object(p))).collect()),
    );
    let site_value = Value::Object(site_obj);

    // Pass 2: posts into their layout.
    for (i, post) in site.posts.iter().enumerate() {
        let mut page = post_objects[i].clone();
        let link = |p: &Post| Value::Object(liquid::object!({ "url": p.url, "title": p.title }));
        page.insert("next".into(), i.checked_sub(1).map(|j| link(&site.posts[j])).unwrap_or(Value::Nil));
        page.insert("previous".into(), site.posts.get(i + 1).map(link).unwrap_or(Value::Nil));
        let content = page.get("content").cloned().unwrap_or(Value::Nil);
        let globals = liquid::object!({ "site": site_value.clone(), "page": page, "content": content });
        write(out, &post.url, &render_layout(post.layout(), &globals).with_context(|| post.id.clone())?)?;
    }

    // Pages: everything else with front matter. The paginated index gets one copy per page.
    let paginate = site.config.get("paginate").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let paginate_path = site.config.get("paginate_path").and_then(|v| v.as_str()).unwrap_or("page:num/");
    let paginated_index = PathBuf::from(paginate_path.split("page:num").next().unwrap_or("")).join("index.html");
    let mut page_count = 0;
    for page in &site.pages {
        if paginate > 0 && page.path == paginated_index {
            let chunks: Vec<_> = post_objects.chunks(paginate).collect();
            let total = chunks.len();
            for (n, chunk) in chunks.iter().enumerate() {
                let num = n + 1;
                let path_for = |k: usize| {
                    if k == 1 { page.url.clone() } else { format!("/{}", paginate_path.replace(":num", &k.to_string())) }
                };
                let page_nav = |k: Option<usize>| match k {
                    Some(k) => (Value::scalar(k as i64), Value::scalar(path_for(k))),
                    None => (Value::Nil, Value::Nil),
                };
                let (prev, prev_path) = page_nav((num > 1).then(|| num - 1));
                let (next, next_path) = page_nav((num < total).then(|| num + 1));
                let paginator = liquid::object!({
                    "page": num as i64,
                    "per_page": paginate as i64,
                    "total_pages": total as i64,
                    "total_posts": post_objects.len() as i64,
                    "posts": chunk.iter().cloned().map(Value::Object).collect::<Vec<_>>(),
                    "previous_page": prev,
                    "previous_page_path": prev_path,
                    "next_page": next,
                    "next_page_path": next_path,
                });
                let mut page_obj = page_object(page);
                page_obj.insert("url".into(), Value::scalar(path_for(num)));
                let html = render_page(&parser, page, page_obj, &site_value, Some(paginator), &render_layout)?;
                let url = path_for(num);
                write(out, &format!("{url}index.html"), &html)?;
                page_count += 1;
            }
            continue;
        }
        let html = render_page(&parser, page, page_object(page), &site_value, None, &render_layout)?;
        write(out, &format!("/{}", page.output_path().display()), &html)?;
        page_count += 1;
    }

    // Tag pages, generated from the tags posts actually use.
    let tags: BTreeSet<&str> = site.posts.iter().flat_map(|p| p.tags.iter().map(String::as_str)).collect();
    if layouts.contains_key("tag") {
        for tag in &tags {
            let url = format!("/tags/{tag}.html");
            let page = liquid::object!({ "title": tag, "tag": tag, "url": url, "layout": "tag" });
            let globals = liquid::object!({ "site": site_value.clone(), "page": page, "content": "" });
            write(out, &url, &render_layout("tag", &globals)?)?;
        }
    }

    for rel in &site.static_files {
        let dest = out.join(rel);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(root.join(rel), &dest).with_context(|| rel.display().to_string())?;
    }
    let site_css = fs::read_to_string(root.join("css/site.css")).context("css/site.css")?;
    write(out, "/css/syntax.css", &markdown::syntax_css(&site_css)?)?;

    if opts.wasm {
        build_canvas(root, &out.join("pkg"))?;
    }
    check_local_references(out)?;
    a11y::check(out)?;

    Ok(Report { posts: site.posts.len(), pages: page_count, tags: tags.len(), files: site.static_files.len() })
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

/// Fail the build if any page points at a local file that isn't in the output:
/// every `src="/..."` and `href="/..."` must resolve the way GitHub Pages would.
fn check_local_references(out: &Path) -> Result<()> {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r##"(?:src|href)="(/[^/"#?][^"#?]*|/)(?:[#?][^"]*)?""##).unwrap());
    let mut broken = Vec::new();
    for entry in walkdir::WalkDir::new(out) {
        let entry = entry?;
        if entry.path().extension().is_none_or(|e| e != "html") {
            continue;
        }
        let html = fs::read_to_string(entry.path())?;
        for cap in RE.captures_iter(&html) {
            let target = &cap[1];
            let rel = target.trim_start_matches('/');
            let path = out.join(rel);
            let found = if target.ends_with('/') {
                path.join("index.html").is_file()
            } else {
                path.is_file() || path.with_extension("html").is_file()
            };
            if !found {
                let page = entry.path().strip_prefix(out).unwrap_or(entry.path()).display().to_string();
                broken.push(format!("  {page} -> {target}"));
            }
        }
    }
    if !broken.is_empty() {
        broken.sort();
        broken.dedup();
        bail!("{} broken local reference(s):\n{}", broken.len(), broken.join("\n"));
    }
    Ok(())
}

fn render_page(
    parser: &liquid::Parser,
    page: &Page,
    page_obj: Object,
    site: &Value,
    paginator: Option<Object>,
    render_layout: &dyn Fn(&str, &Object) -> Result<String>,
) -> Result<String> {
    let name = page.path.display().to_string();
    let mut globals = liquid::object!({ "site": site.clone(), "page": page_obj });
    if let Some(p) = paginator {
        globals.insert("paginator".into(), Value::Object(p));
    }
    let mut content = parser.parse(&page.body).and_then(|t| t.render(&globals)).with_context(|| name.clone())?;
    if page.path.extension().is_some_and(|e| e == "md") {
        content = markdown::render(&content);
    }
    match page.layout() {
        Some(layout) => {
            globals.insert("content".into(), Value::scalar(content));
            render_layout(layout, &globals).with_context(|| name)
        }
        None => Ok(content),
    }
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
        "date": date,
        "category": post.category,
        "categories": post.categories,
        "tags": post.tags,
        "excerpt": excerpt,
        "content": content,
    }));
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

/// Empty `out`, keeping the compiled canvas in `pkg/` when it won't be rebuilt.
fn clear_output(out: &Path, rebuilding_wasm: bool) -> Result<()> {
    fs::create_dir_all(out)?;
    for entry in fs::read_dir(out)? {
        let path = entry?.path();
        if !rebuilding_wasm && path.file_name().is_some_and(|n| n == "pkg") {
            continue;
        }
        if path.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        }
        .with_context(|| format!("clearing {}", path.display()))?;
    }
    Ok(())
}

/// Write `contents` at site URL `url` (a leading `/` is stripped).
fn write(out: &Path, url: &str, contents: &str) -> Result<()> {
    let path = out.join(url.trim_start_matches('/'));
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(&path, contents).with_context(|| path.display().to_string())
}

fn build_canvas(root: &Path, pkg: &Path) -> Result<()> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let status = Command::new(cargo)
        .args(["build", "--release", "-p", "canvas", "--target", "wasm32-unknown-unknown"])
        .current_dir(root)
        .status()
        .context("running cargo for crates/canvas")?;
    if !status.success() {
        bail!("crates/canvas failed to build");
    }
    // In-process wasm-bindgen: no CLI to install, and the version is pinned to
    // match crates/canvas in both Cargo.toml files.
    let wasm = root.join("target/wasm32-unknown-unknown/release/canvas.wasm");
    wasm_bindgen_cli_support::Bindgen::new()
        .input_path(&wasm)
        .web(true)?
        .typescript(false)
        .omit_default_module_path(false)
        .generate(pkg)
        .context("wasm-bindgen")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_reference_check_catches_missing_files() {
        let out = std::env::temp_dir().join(format!("site-refcheck-{}", std::process::id()));
        fs::create_dir_all(out.join("blog")).unwrap();
        fs::write(out.join("blog/index.html"), "").unwrap();
        fs::write(out.join("a.svg"), "").unwrap();
        let ok = r#"<a href="/">x</a><a href="/#faq">x</a><a href="/blog/">x</a><img src="/a.svg"><a href="//cdn.example">x</a>"#;
        fs::write(out.join("index.html"), ok).unwrap();
        assert!(check_local_references(&out).is_ok());

        fs::write(out.join("index.html"), format!(r#"{ok}<img src="/img/qr/missing.svg">"#)).unwrap();
        let err = check_local_references(&out).unwrap_err().to_string();
        assert!(err.contains("index.html -> /img/qr/missing.svg"), "{err}");
        fs::remove_dir_all(&out).unwrap();
    }

    #[test]
    fn highlight_blocks_become_fences() {
        let src = "a\n{% highlight ruby %}\nputs 1\n{% endhighlight %}\nb";
        assert_eq!(jekyll_highlight_to_fences(src), "a\n```ruby\nputs 1\n```\nb");
    }
}
