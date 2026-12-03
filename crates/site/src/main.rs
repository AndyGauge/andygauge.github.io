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
mod memo;
mod og;
mod serve;
mod verify;

use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "Build, serve, and write posts for andygauge.github.io")]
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
        /// Print how long each phase of the build took.
        #[arg(long)]
        timings: bool,
    },
    /// Build repeatedly into a scratch directory and report each phase's
    /// min / median / max. The canvas is never compiled.
    Bench {
        /// Number of measured builds (one warm-up build runs first).
        #[arg(long, default_value_t = 20)]
        runs: usize,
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
        Command::Build { out, no_wasm, timings } => {
            let report = run_build(&cli.root, &build::Options { out, wasm: !no_wasm })?;
            if timings {
                for (phase, took) in &report.phases {
                    eprintln!("  {phase:<20} {took:>10.2?}");
                }
            }
        }
        Command::Bench { runs } => bench(&cli.root, runs)?,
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

pub fn run_build(root: &std::path::Path, opts: &build::Options) -> Result<build::Report> {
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
    Ok(report)
}

fn bench(root: &std::path::Path, runs: usize) -> Result<()> {
    let out = std::env::temp_dir().join(format!("site-bench-{}", std::process::id()));
    let opts = build::Options { out: out.clone(), wasm: false };
    build::build(root, &opts)?; // warm-up: first build populates the scratch dir
    let mut totals = Vec::with_capacity(runs);
    let mut phases: Vec<(&str, Vec<std::time::Duration>)> = Vec::new();
    for _ in 0..runs {
        let start = Instant::now();
        let report = build::build(root, &opts)?;
        totals.push(start.elapsed());
        for (i, (name, took)) in report.phases.into_iter().enumerate() {
            if phases.len() <= i {
                phases.push((name, Vec::new()));
            }
            phases[i].1.push(took);
        }
    }
    let _ = std::fs::remove_dir_all(&out);
    let stats = |v: &mut Vec<std::time::Duration>| {
        v.sort();
        (v[0], v[v.len() / 2], v[v.len() - 1])
    };
    eprintln!("{runs} builds, {} threads\n", rayon::current_num_threads());
    eprintln!("  {:<20} {:>10} {:>10} {:>10}", "phase", "min", "median", "max");
    for (name, mut times) in phases {
        let (min, med, max) = stats(&mut times);
        eprintln!("  {name:<20} {min:>10.2?} {med:>10.2?} {max:>10.2?}");
    }
    let (min, med, max) = stats(&mut totals);
    eprintln!("  {:<20} {min:>10.2?} {med:>10.2?} {max:>10.2?}", "total");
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
