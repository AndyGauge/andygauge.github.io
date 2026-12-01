//! `site`: the static site generator for andygauge.github.io.
//!
//! It reads the Jekyll-shaped tree at the repo root (`_config.yml`, `_data/`,
//! `_layouts/`, `_includes/`, `_posts/`), renders it with Liquid, and writes `_site/`.

mod a11y;
mod books;
mod build;
mod content;
mod liquid_ext;
mod markdown;
mod serve;
mod verify;

use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(about = "Build, serve, and write posts for andygauge.github.io")]
struct Cli {
    /// Site source directory.
    #[arg(long, default_value = ".", global = true)]
    root: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Render the site.
    Build {
        #[arg(long, default_value = "_site")]
        out: PathBuf,
        /// Skip compiling the WebGPU canvas (crates/canvas).
        #[arg(long)]
        no_wasm: bool,
    },
    /// Build, serve on localhost, and rebuild when sources change.
    Serve {
        #[arg(long, default_value = "_site")]
        out: PathBuf,
        #[arg(long, default_value_t = 4000)]
        port: u16,
        #[arg(long)]
        no_wasm: bool,
    },
    /// Check that every linked andygauge.github.io/<project>/ page is a live
    /// GitHub Pages site (repo exists, Pages enabled, URL returns 200). Needs
    /// the network; run after `build`.
    Verify {
        #[arg(long, default_value = "_site")]
        out: PathBuf,
    },
    /// Scaffold `_posts/<today>-<slug>.md`.
    New {
        /// Post title, e.g. "Rewriting My Blog in Rust".
        title: String,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Build { out, no_wasm } => {
            run_build(&cli.root, &build::Options { out, wasm: !no_wasm })?;
        }
        Command::Serve { out, port, no_wasm } => {
            let opts = build::Options { out, wasm: !no_wasm };
            run_build(&cli.root, &opts)?;
            serve::serve(&cli.root, opts, port)?;
        }
        Command::Verify { out } => {
            let config: serde_yaml::Value =
                serde_yaml::from_str(&std::fs::read_to_string(cli.root.join("_config.yml"))?)?;
            let url = config.get("url").and_then(|v| v.as_str()).unwrap_or_default();
            verify::verify(url, &cli.root.join(out))?;
        }
        Command::New { title } => new_post(&cli.root, &title)?,
    }
    Ok(())
}

pub fn run_build(root: &std::path::Path, opts: &build::Options) -> Result<()> {
    let start = Instant::now();
    let report = build::build(root, opts)?;
    eprintln!(
        "built {} posts, {} pages, {} tags, {} files -> {} in {:.2?}",
        report.posts,
        report.pages,
        report.tags,
        report.files,
        opts.out.display(),
        start.elapsed()
    );
    Ok(())
}

fn new_post(root: &std::path::Path, title: &str) -> Result<()> {
    let slug: String = title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let today = chrono::Local::now().format("%Y-%m-%d");
    let path = root.join("_posts").join(format!("{today}-{slug}.md"));
    if path.exists() {
        bail!("{} already exists", path.display());
    }
    let year = chrono::Local::now().format("%Y");
    std::fs::write(
        &path,
        format!("---\nlayout: post\ntitle: {title:?}\ntags: [ '{year}' ]\n---\n\n"),
    )?;
    println!("created {}", path.display());
    Ok(())
}
