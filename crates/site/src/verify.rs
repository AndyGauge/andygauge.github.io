//! `site verify`: check every link to another project on this GitHub Pages
//! account (`https://andygauge.github.io/<project>/...`) against the real thing.
//!
//! A missing project page still "works" when clicked, because GitHub Pages
//! serves this site's own 404 page. So for each linked project we ask GitHub
//! whether the repo exists and has Pages enabled, then fetch each linked URL and
//! require a 200. This hits the network, so it is a separate step from `build`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::Deserialize;
use walkdir::WalkDir;

const USER_AGENT: &str = "andygauge.github.io-site-verify";

#[derive(Deserialize)]
struct Repo {
    has_pages: bool,
}

/// Every linked project, the URLs that point into it, and the pages they appear on.
type Links = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

pub fn verify(site_url: &str, out: &Path) -> Result<()> {
    let host = site_url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let owner = host
        .strip_suffix(".github.io")
        .with_context(|| format!("_config.yml url {site_url:?} is not a github.io user site"))?;
    let links = collect(host, out)?;
    let token = github_token();
    if token.is_none() {
        eprintln!("verify: no GITHUB_TOKEN / GH_TOKEN / `gh auth token`; using GitHub's anonymous rate limit");
    }
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .build()
        .new_agent();

    let problems: Vec<String> = thread::scope(|scope| {
        let handles: Vec<_> = links
            .iter()
            .map(|(project, urls)| {
                let (agent, token) = (&agent, token.as_deref());
                scope.spawn(move || check_project(agent, token, owner, project, urls))
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().expect("checker thread panicked")).collect()
    });

    let url_count: usize = links.values().map(BTreeMap::len).sum();
    if !problems.is_empty() {
        bail!("{} of {} linked project URL(s) failed:\n{}", problems.len(), url_count, problems.join("\n"));
    }
    eprintln!("verify: {} projects, {url_count} URLs, all live on GitHub Pages", links.len());
    Ok(())
}

fn check_project(
    agent: &ureq::Agent,
    token: Option<&str>,
    owner: &str,
    project: &str,
    urls: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<String> {
    let report = |url: &str, why: String| {
        let pages: Vec<&str> = urls[url].iter().map(String::as_str).collect();
        format!("  {url}\n    {why}\n    linked from: {}", pages.join(", "))
    };

    let mut request = agent
        .get(format!("https://api.github.com/repos/{owner}/{project}"))
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json");
    if let Some(token) = token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let repo_problem = match request.call() {
        Ok(mut response) => match response.status().as_u16() {
            200 => match response.body_mut().read_json::<Repo>() {
                Ok(repo) if repo.has_pages => None,
                Ok(_) => Some(format!("repo {owner}/{project} exists but GitHub Pages is not enabled")),
                Err(e) => Some(format!("could not read GitHub's answer for {owner}/{project}: {e}")),
            },
            404 => Some(format!("no public repo {owner}/{project} on GitHub (renamed, private, or deleted?)")),
            403 | 429 => Some("GitHub API rate limit hit; set GITHUB_TOKEN and retry".to_string()),
            code => Some(format!("GitHub API returned {code} for {owner}/{project}")),
        },
        Err(e) => Some(format!("GitHub API request for {owner}/{project} failed: {e}")),
    };

    let mut problems = Vec::new();
    for url in urls.keys() {
        let live = match agent.get(url).header("User-Agent", USER_AGENT).call() {
            Ok(response) if response.status() == 200 => None,
            Ok(response) => Some(format!("page returned HTTP {}", response.status().as_u16())),
            Err(e) => Some(format!("page request failed: {e}")),
        };
        let why: Vec<String> = repo_problem.iter().cloned().chain(live).collect();
        if !why.is_empty() {
            problems.push(report(url, why.join("; ")));
        }
    }
    problems
}

/// Links to `https://<host>/<project>/...` in the built HTML, grouped by project.
/// Paths that belong to this site itself (`/blog/`, `/2026/...`) are skipped;
/// `build` already checks those.
fn collect(host: &str, out: &Path) -> Result<Links> {
    let re = Regex::new(&format!(r##"(?:href|src)="(https?://{}(/[^"#?]*)?)[^"]*""##, regex::escape(host)))?;
    let mut links = Links::new();
    for entry in WalkDir::new(out) {
        let entry = entry?;
        if entry.path().extension().is_none_or(|e| e != "html") {
            continue;
        }
        let html = fs::read_to_string(entry.path())?;
        let page = format!("/{}", entry.path().strip_prefix(out)?.display());
        for cap in re.captures_iter(&html) {
            let path = cap.get(2).map_or("/", |m| m.as_str());
            let Some(project) = path.trim_start_matches('/').split('/').next().filter(|p| !p.is_empty()) else {
                continue;
            };
            if out.join(project).exists() || out.join(format!("{project}.html")).exists() {
                continue;
            }
            links
                .entry(project.to_string())
                .or_default()
                .entry(cap[1].replace("http://", "https://"))
                .or_default()
                .insert(page.clone());
        }
    }
    Ok(links)
}

fn github_token() -> Option<String> {
    for var in ["GITHUB_TOKEN", "GH_TOKEN"] {
        if let Ok(token) = std::env::var(var)
            && !token.is_empty()
        {
            return Some(token);
        }
    }
    let output = Command::new("gh").args(["auth", "token"]).output().ok()?;
    let token = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (output.status.success() && !token.is_empty()).then_some(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_project_links_but_not_own_pages() {
        let out = std::env::temp_dir().join(format!("site-verify-{}", std::process::id()));
        fs::create_dir_all(out.join("blog")).unwrap();
        let html = r#"
            <a href="https://andygauge.github.io/deja-vu/">a</a>
            <a href="https://andygauge.github.io/deja-vu/ch1.html#x">b</a>
            <a href="http://andygauge.github.io/rust-reviewing-rust/">c</a>
            <a href="https://andygauge.github.io/blog/">own page</a>
            <a href="https://andygauge.github.io/">home</a>
            <a href="https://example.com/deja-vu/">elsewhere</a>"#;
        fs::write(out.join("index.html"), html).unwrap();
        let links = collect("andygauge.github.io", &out).unwrap();
        fs::remove_dir_all(&out).unwrap();

        assert_eq!(links.keys().collect::<Vec<_>>(), ["deja-vu", "rust-reviewing-rust"]);
        assert_eq!(links["deja-vu"].len(), 2);
        assert!(links["rust-reviewing-rust"].contains_key("https://andygauge.github.io/rust-reviewing-rust/"));
        assert!(links["deja-vu"]["https://andygauge.github.io/deja-vu/"].contains("/index.html"));
    }
}
