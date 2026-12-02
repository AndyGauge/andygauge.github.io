//! `site serve`: a static file server over the output directory that rebuilds
//! when sources change. The wasm canvas is only recompiled when `crates/canvas` changes.
//!
//! Hot reload: every served HTML page gets a script that long-polls `/__reload`.
//! The poll is answered when a build finishes. A CSS-only change swaps the
//! stylesheets in place (the page and the ink canvas keep their state); anything
//! else reloads the page. A failed build shows its error in an overlay instead,
//! and the next good build reloads. Nothing is added to the files in the output
//! directory.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};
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
    let reloads = Arc::new(Reloads::default());
    let notify = reloads.clone();
    thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut changed = vec![first];
            // Let a burst of saves settle into one rebuild.
            while let Ok(path) = rx.recv_timeout(Duration::from_millis(150)) {
                changed.push(path);
            }
            changed.retain(|p| !ignored.iter().any(|i| p.starts_with(i)));
            // Dotfiles (.DS_Store, editor swap files) never reach the output.
            changed.retain(|p| !p.strip_prefix(&rebuild_root).is_ok_and(|r| r.iter().any(|c| c.as_encoded_bytes().starts_with(b"."))));
            if changed.is_empty() {
                continue;
            }
            let canvas = wasm && changed.iter().any(|p| p.starts_with(rebuild_root.join("crates/canvas")));
            let opts = build::Options { out: opts.out.clone(), wasm: canvas };
            match crate::run_build(&rebuild_root, &opts) {
                Ok(_) => {
                    let css_only = changed.iter().all(|p| p.extension().is_some_and(|e| e == "css"));
                    notify.publish(if css_only { "css" } else { "page" }, None);
                }
                Err(e) => {
                    eprintln!("build failed: {e:#}");
                    notify.publish("error", Some(format!("{e:#}")));
                }
            }
        }
    });

    let server = Server::http(("127.0.0.1", port)).map_err(|e| anyhow::anyhow!(e))?;
    eprintln!("serving {} at http://localhost:{port}/", out.display());
    for request in server.incoming_requests() {
        if let Some(seen) = request.url().strip_prefix("/__reload?v=") {
            let seen = seen.parse().unwrap_or(u64::MAX);
            let reloads = reloads.clone();
            // Held open until the next build, so it gets a thread of its own.
            thread::spawn(move || {
                let _ = request.respond(
                    Response::from_string(reloads.wait(seen))
                        .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap()),
                );
            });
            continue;
        }
        let path = resolve(&out, request.url());
        let response = match path.as_deref().map(fs::read) {
            Some(Ok(mut body)) => {
                let mime = mime_for(path.as_deref().unwrap());
                if mime.starts_with("text/html") {
                    body = inject_reload(body, &reloads.current());
                }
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

/// Counts finished builds, and wakes the pages waiting on `/__reload`.
#[derive(Default)]
struct Reloads {
    state: Mutex<BuildState>,
    changed: Condvar,
}

#[derive(Default, Clone, Debug, PartialEq)]
struct BuildState {
    generation: u64,
    /// `css`, `page` or `error`: what the page should do.
    kind: &'static str,
    error: Option<String>,
}

impl BuildState {
    /// The `/__reload` answer: `<generation> <kind>`, then the error, if any.
    fn message(&self) -> String {
        format!("{} {}\n{}", self.generation, self.kind, self.error.as_deref().unwrap_or(""))
    }
}

impl Reloads {
    fn current(&self) -> BuildState {
        self.state.lock().unwrap().clone()
    }

    fn publish(&self, kind: &'static str, error: Option<String>) {
        let mut state = self.state.lock().unwrap();
        *state = BuildState { generation: state.generation + 1, kind, error };
        self.changed.notify_all();
    }

    /// Blocks until the build count differs from `seen`, or 25 s pass (the
    /// answer is then `none`, and the page asks again). A page from before a
    /// server restart differs at once.
    fn wait(&self, seen: u64) -> String {
        let state = self.state.lock().unwrap();
        let (state, _) = self
            .changed
            .wait_timeout_while(state, Duration::from_secs(25), |s| s.generation == seen)
            .unwrap();
        if state.generation == seen { format!("{seen} none\n") } else { state.message() }
    }
}

const RELOAD_SCRIPT: &str = r#"<script>
((v, error) => {
  let overlay = null;
  const show = (text) => {
    if (!overlay) {
      overlay = document.createElement("div");
      overlay.style.cssText = "position:fixed;inset:0;z-index:2147483647";
      const root = overlay.attachShadow({ mode: "open" });
      root.innerHTML = `<style>
        .back{position:fixed;inset:0;background:rgb(0 0 0/.55);display:grid;place-items:center;padding:16px}
        .panel{width:min(56rem,100%);max-height:85vh;display:grid;grid-template-rows:auto 1fr;background:#16181d;color:#e6e8ec;border:1px solid #3a3f48;border-top:3px solid #f0646a;border-radius:8px;box-shadow:0 20px 60px rgb(0 0 0/.5);font:14px/1.5 system-ui,sans-serif}
        header{display:flex;gap:12px;align-items:baseline;justify-content:space-between;padding:12px 16px;border-bottom:1px solid #2a2e35}
        h2{margin:0;font-size:15px;color:#ff8a8f}
        small{color:#9aa1ac}
        button{font:inherit;color:#e6e8ec;background:#262a31;border:1px solid #3a3f48;border-radius:6px;padding:2px 10px;cursor:pointer}
        button:focus-visible{outline:2px solid #6aa8ff;outline-offset:2px}
        pre{margin:0;padding:16px;overflow:auto;font:13px/1.55 ui-monospace,SFMono-Regular,Menlo,monospace;white-space:pre}
      </style>
      <div class="back"><div class="panel" role="alertdialog" aria-labelledby="t">
        <header><div><h2 id="t">Build failed</h2><small>Fix the source and save. The page reloads on the next good build.</small></div><button type="button">Dismiss (Esc)</button></header>
        <pre></pre></div></div>`;
      const hide = () => { overlay.remove(); };
      root.querySelector("button").onclick = hide;
      addEventListener("keydown", (e) => e.key === "Escape" && hide());
    }
    overlay.shadowRoot.querySelector("pre").textContent = text;
    document.documentElement.append(overlay);
  };
  if (error) show(error);
  (async () => {
    for (;;) {
      try {
        const body = await (await fetch("/__reload?v=" + v)).text();
        const newline = body.indexOf("\n");
        const [g, kind] = body.slice(0, newline).split(" ");
        if (+g === v) continue;
        v = +g;
        if (kind === "error") { error = body.slice(newline + 1); show(error); continue; }
        if (kind !== "css" || error) return location.reload();
        for (const link of document.querySelectorAll('link[rel="stylesheet"]')) {
          const url = new URL(link.href);
          if (url.origin !== location.origin) continue;
          url.searchParams.set("v", v);
          link.href = url;
        }
      } catch {
        await new Promise((r) => setTimeout(r, 1000)); // server restarting
      }
    }
  })();
})(GENERATION, ERROR);
</script>
"#;

/// Adds the hot-reload script before the page's last `</body>`. While the
/// build is broken, the script opens with the error showing.
fn inject_reload(mut html: Vec<u8>, state: &BuildState) -> Vec<u8> {
    let script = RELOAD_SCRIPT
        .replace("GENERATION", &state.generation.to_string())
        .replace("ERROR", &js_string(state.error.as_deref()));
    let at = html.windows(7).rposition(|w| w.eq_ignore_ascii_case(b"</body>")).unwrap_or(html.len());
    html.splice(at..at, script.into_bytes());
    html
}

/// A JS string literal (or `null`) that's also safe inside a `<script>` element.
fn js_string(text: Option<&str>) -> String {
    let Some(text) = text else { return "null".into() };
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '<' => out.push_str("\\u003c"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reload_script_goes_before_the_last_body_close() {
        let state = BuildState { generation: 7, kind: "page", error: None };
        let html = String::from_utf8(inject_reload(b"<body><p>a</p></BODY>".to_vec(), &state)).unwrap();
        assert!(html.starts_with("<body><p>a</p><script>"));
        assert!(html.ends_with("</script>\n</BODY>"));
        assert!(html.contains("})(7, null);"));
    }

    #[test]
    fn a_broken_build_opens_the_page_with_its_error() {
        let error = "5 |  {{ site.description }</p>\n  = expected \"Literal\" </script>\u{2028}";
        let state = BuildState { generation: 3, kind: "error", error: Some(error.into()) };
        let html = String::from_utf8(inject_reload(b"</body>".to_vec(), &state)).unwrap();
        assert_eq!(html.matches("</script>").count(), 1, "the error can't close the script early");
        assert!(html.contains(r#"})(3, "5 |  {{ site.description }\u003c/p>\n  = expected \"Literal\" \u003c/script>\u2028");"#));
        assert_eq!(state.message(), format!("3 error\n{error}"));
    }

    #[test]
    fn a_waiting_page_wakes_on_the_next_build() {
        let reloads = Arc::new(Reloads::default());
        let waiter = {
            let reloads = reloads.clone();
            thread::spawn(move || reloads.wait(0))
        };
        thread::sleep(Duration::from_millis(50));
        reloads.publish("css", None);
        assert_eq!(waiter.join().unwrap(), "1 css\n");
        assert_eq!(reloads.wait(5), "1 css\n", "a stale generation answers at once");
    }
}
