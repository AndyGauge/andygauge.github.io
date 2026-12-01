//! `site serve`: a static file server over the output directory that rebuilds
//! when sources change. The wasm canvas is only recompiled when `crates/canvas` changes.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::Result;
use notify::{RecursiveMode, Watcher};
use tiny_http::{Header, Response, Server};

use crate::build;

pub fn serve(root: &Path, opts: build::Options, port: u16) -> Result<()> {
    let root = fs::canonicalize(root)?;
    let out = root.join(&opts.out);
    let wasm = opts.wasm;

    let (tx, rx) = mpsc::channel::<PathBuf>();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event {
            for path in event.paths {
                let _ = tx.send(path);
            }
        }
    })?;
    watcher.watch(&root, RecursiveMode::Recursive)?;

    let ignored: Vec<PathBuf> = [opts.out.as_path(), Path::new("target"), Path::new(".git")]
        .iter()
        .map(|p| root.join(p))
        .collect();
    let rebuild_root = root.clone();
    thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut changed = vec![first];
            // Let a burst of saves settle into one rebuild.
            while let Ok(path) = rx.recv_timeout(Duration::from_millis(150)) {
                changed.push(path);
            }
            changed.retain(|p| !ignored.iter().any(|i| p.starts_with(i)));
            if changed.is_empty() {
                continue;
            }
            let canvas = wasm && changed.iter().any(|p| p.starts_with(rebuild_root.join("crates/canvas")));
            let opts = build::Options { out: opts.out.clone(), wasm: canvas };
            if let Err(e) = crate::run_build(&rebuild_root, &opts) {
                eprintln!("build failed: {e:#}");
            }
        }
    });

    let server = Server::http(("127.0.0.1", port)).map_err(|e| anyhow::anyhow!(e))?;
    eprintln!("serving {} at http://localhost:{port}/", out.display());
    for request in server.incoming_requests() {
        let path = resolve(&out, request.url());
        let response = match path.as_deref().map(fs::read) {
            Some(Ok(body)) => {
                let mime = mime_for(path.as_deref().unwrap());
                Response::from_data(body).with_header(Header::from_bytes("Content-Type", mime).unwrap())
            }
            _ => {
                let body = fs::read(out.join("404.html")).unwrap_or_default();
                Response::from_data(body)
                    .with_status_code(404)
                    .with_header(Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap())
            }
        };
        let _ = request.respond(response);
    }
    Ok(())
}

/// Map a request path to a file the way GitHub Pages does: `/dir/` -> `dir/index.html`,
/// `/page` -> `page.html`. Refuses paths that climb out of `out`.
fn resolve(out: &Path, url: &str) -> Option<PathBuf> {
    let path = url.split(['?', '#']).next().unwrap_or("/");
    let path = percent_decode(path);
    let rel = Path::new(path.trim_start_matches('/'));
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let candidate = out.join(rel);
    if candidate.is_dir() {
        return Some(candidate.join("index.html")).filter(|p| p.is_file());
    }
    if candidate.is_file() {
        return Some(candidate);
    }
    Some(candidate.with_extension("html")).filter(|p| p.is_file())
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn mime_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "json" => "application/json",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "ttf" => "font/ttf",
        "woff2" => "font/woff2",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}
