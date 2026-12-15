//! `hangar`: run the app, create a home, check it, or run one automation.

mod starter;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use hangar_core::enums::CheckStatus;
use hangar_engine::Engine;
use hangar_engine::runner::StartRun;
use serde_json::{Map, Value};

#[derive(Parser)]
#[command(name = "hangar", version, about = "A local-first control plane for your agentic automations")]
struct Cli {
    /// The Hangar home (definitions and local state).
    #[arg(long, global = true, env = "HANGAR_HOME")]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the app: the scheduler, the API and the web UI.
    Serve {
        /// Address to listen on (default: `listen` in hangar.yaml).
        #[arg(long)]
        listen: Option<SocketAddr>,
        /// Open the UI in the browser once it is up.
        #[arg(long)]
        open: bool,
    },
    /// Create a home with example definitions (existing files are kept).
    Init,
    /// Validate the definitions and run every health check.
    Check,
    /// Run one automation in the foreground and print its result.
    Run {
        automation: String,
        /// An input as `name=value` (repeatable).
        #[arg(long = "input", short = 'i', value_parser = parse_input)]
        inputs: Vec<(String, String)>,
    },
}

fn parse_input(s: &str) -> Result<(String, String), String> {
    s.split_once('=').map(|(k, v)| (k.trim().to_string(), v.to_string())).ok_or_else(|| format!("`{s}` is not name=value"))
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_env("HANGAR_LOG").unwrap_or_else(|_| "info".into()))
        .with_target(false)
        .init();
    let cli = Cli::parse();
    let home = cli.home.unwrap_or_else(hangar_core::layout::default_home);
    match cli.command {
        Command::Serve { listen, open } => serve(home, listen, open).await,
        Command::Init => init(&home),
        Command::Check => check(home).await,
        Command::Run { automation, inputs } => run(home, &automation, inputs).await,
    }
}

async fn serve(home: PathBuf, listen: Option<SocketAddr>, open: bool) -> Result<()> {
    let engine = Engine::builder(&home).build().with_context(|| format!("cannot open {}", home.display()))?;
    let reg = engine.registry();
    let addr = match listen {
        Some(a) => a,
        None => reg.settings.listen.parse().context("`listen` in hangar.yaml is not a valid address")?,
    };
    if !addr.ip().is_loopback() {
        bail!("Hangar only listens on a loopback address (got {addr})");
    }
    for p in &reg.problems {
        tracing::warn!("{}: {}", p.file, p.message);
    }
    let recovered = engine.recover().await?;
    if recovered > 0 {
        tracing::warn!("{recovered} run(s) were interrupted by the last shutdown and are marked failed");
    }
    engine.spawn_scheduler();
    let checker = engine.clone();
    tokio::spawn(async move {
        checker.health_all().await;
    });
    if open {
        let url = format!("http://{addr}");
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let _ = tokio::process::Command::new("open").arg(url).status().await;
        });
    }
    hangar_server::serve(engine, addr).await?;
    Ok(())
}

fn init(home: &std::path::Path) -> Result<()> {
    let written = starter::write(home)?;
    println!("Hangar home: {}", home.display());
    if written.is_empty() {
        println!("Nothing to do; every starter file already exists.");
    } else {
        for f in written {
            println!("  created {f}");
        }
    }
    println!("\nNext: `hangar check`, then `hangar serve --open`.");
    Ok(())
}

async fn check(home: PathBuf) -> Result<()> {
    let engine = Engine::builder(&home).build()?;
    let reg = engine.registry();
    println!("Hangar home: {}", home.display());
    println!(
        "{} automation(s), {} skill(s), {} guideline(s), {} knowledge pack(s), {} connector(s), {} action(s)",
        reg.automations.len(),
        reg.skills.len(),
        reg.guidelines.len(),
        reg.knowledge.len(),
        reg.connectors.len(),
        reg.actions.len()
    );
    if !reg.problems.is_empty() {
        println!("\nProblems:");
        for p in &reg.problems {
            println!("  ✗ {}: {}", p.file, p.message);
        }
    }
    let mut worst = CheckStatus::Pass;
    for report in engine.health_all().await {
        println!("\n{} — {}", report.subject, report.status);
        for c in &report.checks {
            let mark = match c.status {
                CheckStatus::Pass => "✓",
                CheckStatus::Skip => "–",
                CheckStatus::Warn => "!",
                CheckStatus::Fail => "✗",
            };
            println!("  {mark} {}: {}", c.label, c.detail);
            if let (Some(r), true) = (&c.remedy, c.status >= CheckStatus::Warn) {
                println!("      fix: {r}");
            }
        }
        worst = worst.max(report.status);
    }
    if worst == CheckStatus::Fail || !reg.problems.is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

async fn run(home: PathBuf, automation: &str, inputs: Vec<(String, String)>) -> Result<()> {
    let engine = Engine::builder(&home).build()?;
    let inputs: Map<String, Value> = inputs.into_iter().map(|(k, v)| (k, Value::String(v))).collect();
    let run = engine.start_run(automation, StartRun::manual(inputs)).await?;
    println!("Run {} started: {}", run.id, run.title);
    let run = loop {
        let r = engine.store().get_run(&run.id).await?;
        if r.status.is_terminal() && !engine.is_active(&r.id) {
            break r;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    println!("Status: {} ({})", run.status, run.closure);
    if let Some(s) = &run.summary {
        println!("\n{s}");
    }
    if let Some(e) = &run.error {
        println!("\nError: {e}");
    }
    let items = engine.store().list_items(hangar_store::ItemFilter { run_id: Some(run.id.clone()), ..Default::default() }).await?;
    if !items.is_empty() {
        println!("\nAction items:");
        for i in items {
            println!("  [{}] {} ({}, {})", i.status, i.title, i.priority, i.owner);
        }
    }
    if run.status != hangar_core::enums::RunStatus::Succeeded {
        std::process::exit(1);
    }
    Ok(())
}
