//! `hangar`: run the app, create a home, check it, run one automation, or try
//! everything on a demo home.

mod demo;
mod docs;
mod fake_agent;
mod first_run;
mod import;
mod menubar;
mod starter;

use std::net::SocketAddr;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use hangar_core::enums::{Agent, CheckStatus};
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
    /// Open the running app in the browser, signed in: a one-time link
    /// (30 seconds) that gives this browser a session.
    Open {
        /// Print the link instead of opening it (for scripts).
        #[arg(long)]
        print: bool,
        /// Sign every browser out instead (they need `hangar open` again).
        #[arg(long)]
        rotate: bool,
        /// Open this page: inbox, items or settings.
        #[arg(long, value_parser = ["inbox", "items", "settings"], conflicts_with = "rotate")]
        page: Option<String>,
    },
    /// The macOS menu bar app (#91): a status item and a global capture shortcut that talk to the running Hangar.
    App {
        #[command(subcommand)]
        command: AppCommand,
    },
    /// Create a home with example definitions (existing files are kept), then find your AI
    /// tools and GitHub login, check them and try a few starters on your real data. You
    /// confirm once; nothing is switched on or sent.
    Init {
        /// Confirm setup without asking (it still never switches anything on).
        #[arg(long)]
        yes: bool,
        /// Only write the files; skip finding and trying.
        #[arg(long)]
        no_setup: bool,
    },
    /// Validate the definitions and run every health check. Each definition
    /// problem Hangar can fix by itself shows its fix.
    Check {
        /// Apply Hangar's own fixes (each shown as a diff). Fixes that touch
        /// more than wording (capabilities, triggers, permissions…) are only
        /// shown, unless `--yes` is also given.
        #[arg(long)]
        fix: bool,
        /// With `--fix`: also apply fixes that touch more than wording.
        #[arg(long, requires = "fix")]
        yes: bool,
    },
    /// Show the AI tools and what each enforces; with a tool, run its safety
    /// check (one short run in a scratch folder, about a cent).
    Verify {
        /// claude, codex or antigravity.
        #[arg(value_parser = parse_agent)]
        tool: Option<Agent>,
    },
    /// List every automation, skill, guideline and knowledge pack with what it
    /// is for, to see what can be reused.
    Catalog {
        /// Print JSON (for AI tools and scripts).
        #[arg(long)]
        json: bool,
    },
    /// Run one automation in the foreground and print its result.
    Run {
        automation: String,
        /// An input as `name=value` (repeatable).
        #[arg(long = "input", short = 'i', value_parser = parse_input)]
        inputs: Vec<(String, String)>,
    },
    /// Run an automation's evals (its test events in `evals/`) on its real AI
    /// tool, judge them and compare with the baseline. Nothing they draft is
    /// acted on.
    Eval {
        automation: String,
        /// Only this eval (repeatable).
        #[arg(long = "name")]
        names: Vec<String>,
        /// Make this set the baseline later sets are compared with.
        #[arg(long)]
        accept: bool,
        /// List the evals and their problems; run nothing.
        #[arg(long)]
        list: bool,
    },
    /// Your profile: named values (your address, name, handles) that
    /// definitions use as `{{profile.<key>}}`. Lists them and where each is used.
    Profile {
        #[command(subcommand)]
        command: Option<ProfileCommand>,
    },
    /// The friction log (#41): how much effort Hangar asks of you, kept on this
    /// machine only (`friction_log` in hangar.yaml turns it off).
    Friction {
        #[command(subcommand)]
        command: FrictionCommand,
    },
    /// Write one automation, and what it leans on, as a single readable file (#89): `<id>.hangar.yaml`. Never a
    /// secret, a run record, a draft or a value of your profile. `hangar import` reads it back.
    Export {
        /// The automation.
        id: String,
        /// The file to write; it must not exist yet. Without it, a new file under `exports/` in the home.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Include the automation's evals (they hold real event text from your runs).
        #[arg(long)]
        with_evals: bool,
        /// Say that a finding (its key, printed by an export that stopped on it) is not a secret.
        #[arg(long = "not-secret", value_name = "KEY")]
        not_secret: Vec<String>,
    },
    /// Read a bundle made by `hangar export` and bring its automation in, paused (#89). In a terminal each thing it
    /// asks for is asked, default no; otherwise it prints every key and writes only the keys you give with --accept.
    Import {
        /// The bundle file.
        file: PathBuf,
        /// The id to give the automation (Hangar suggests one).
        #[arg(long = "as", value_name = "ID")]
        id: Option<String>,
        /// Allow one thing it asks for, by its key (printed by a run without --accept). Repeat for each.
        #[arg(long, value_name = "KEY")]
        accept: Vec<String>,
        /// Say that a finding (its key) is not a secret.
        #[arg(long = "not-secret", value_name = "KEY")]
        not_secret: Vec<String>,
        /// What to do with a name this home has: kind:id=home|local|rename (kind: skill, guideline, knowledge, action).
        #[arg(long, value_name = "KIND:ID=CHOICE")]
        pick: Vec<String>,
    },
    /// Try the whole flow on a demo home with sample data: runs, cases, drafts,
    /// action items, health. Offline and free: its `claude` is a fake.
    Test {
        /// Where to create the demo home (must be missing or empty; default: a new temporary folder).
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Address to serve the demo on (kept apart from your real Hangar).
        #[arg(long, default_value = "127.0.0.1:7879")]
        listen: SocketAddr,
        /// Do not open the browser.
        #[arg(long)]
        no_open: bool,
        /// Seed the demo and exit instead of serving it.
        #[arg(long)]
        no_serve: bool,
    },
    /// Print the reference for a kind of definition (`hangar docs` lists the topics).
    Docs {
        /// home, automation, connectors, actions, knowledge, skills, guidelines, descriptions, tags, profile, bundle, settings, or `all`.
        topic: Option<String>,
    },
    /// The agent skills for writing Hangar definitions, for Claude Code, Codex and Antigravity.
    Skills {
        #[command(subcommand)]
        command: SkillsCommand,
    },
    /// The demo's offline stand-in for `claude -p` (used by `hangar test`).
    #[command(hide = true)]
    FakeClaude {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Hangar's approver for one delivery: Claude Code's permission prompt
    /// (an MCP server on stdio). Started by Claude Code, never by hand.
    #[command(hide = true)]
    ApproveMcp { expect: std::path::PathBuf, log: std::path::PathBuf },
    /// Verify safety's pinned-call probe server (internal).
    #[command(hide = true)]
    ProbeMcp { dir: std::path::PathBuf },
    /// Hangar-run tools for one run, as an MCP server (started by the AI tool).
    #[command(hide = true)]
    ToolsMcp { spec: std::path::PathBuf },
    /// Knowledge lookup for one run, as an MCP server over its snapshot (started by the AI tool).
    #[command(hide = true)]
    KnowledgeMcp { spec: std::path::PathBuf },
    /// The demo's offline stand-in for `codex exec` (used by `hangar test`).
    #[command(hide = true)]
    FakeCodex {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The demo's offline stand-in for `agy -p` (used by `hangar test`).
    #[command(hide = true)]
    FakeAgy {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
enum AppCommand {
    /// Build the menu bar app on this Mac from the sources inside this program, sign it and put it in ~/Applications.
    /// Needs Apple's Command Line Tools. Run it again to update the app.
    Install {
        /// Only when the app is already installed (what `install.sh` runs on an upgrade).
        #[arg(long)]
        if_installed: bool,
        /// Build the app into this folder and stop (for CI and a look at the result).
        #[arg(long, hide = true)]
        out: Option<PathBuf>,
        /// Install into this folder instead of ~/Applications (for tests).
        #[arg(long, hide = true)]
        into: Option<PathBuf>,
        /// The app's folder name (for tests; the default is Hangar.app).
        #[arg(long, hide = true, default_value = menubar::APP_NAME)]
        app_name: String,
    },
    /// Quit the app, delete it and end its session. Hangar itself keeps running.
    Remove,
    /// Open the gate that refuses the app while an AI tool failed Verify safety's `app-channel` line and cannot pass it
    /// (its sandbox hides the program, say). Audited; only for you at a terminal.
    ClearGate {
        /// claude, codex or antigravity.
        #[arg(value_parser = parse_agent)]
        tool: Agent,
    },
    /// Whether the app is installed, its version, and when it last talked to Hangar.
    Status,
    /// What the menu bar app asks when it starts: whether Hangar runs, where, and a session of its own, as JSON on
    /// stdout (never in an argument list or a file). Run by the app, not by hand.
    #[command(hide = true)]
    Connect {
        /// The app's own version, noted on its session.
        #[arg(long, default_value = "")]
        app_version: String,
    },
}

#[derive(Subcommand)]
enum ProfileCommand {
    /// Add or change a value (checked by type; undone if a definition would break).
    Set {
        key: String,
        value: String,
        /// text (default), email, url or handle.
        #[arg(long = "type")]
        ty: Option<String>,
        /// What it is for.
        #[arg(long)]
        description: Option<String>,
    },
    /// Remove a value (refused while a definition uses it).
    Unset { key: String },
    /// List addresses written out in more than one definition, or that a value
    /// already holds, with the key to use. Changes nothing.
    Suggest,
}

#[derive(Subcommand)]
enum FrictionCommand {
    /// Write the log to a new local file (never to a network): CSV or JSON, only the fields
    /// `docs/definitions.md` lists. Without --out, a new file under `exports/` in the home.
    #[command(group(clap::ArgGroup::new("format").required(true).args(["csv", "json"])))]
    Export {
        #[arg(long)]
        csv: bool,
        #[arg(long)]
        json: bool,
        /// The file to write; it must not exist yet.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum SkillsCommand {
    /// List the skills this binary ships.
    List,
    /// Copy them where your AI tools load skills: ~/.agents/skills (Codex, Antigravity) and
    /// ~/.claude/skills (Claude Code).
    Install {
        /// One skills folder instead (a project's `.agents/skills` or `.claude/skills` works too).
        #[arg(long)]
        to: Option<PathBuf>,
        /// Replace skills you have edited.
        #[arg(long)]
        force: bool,
    },
}

fn parse_agent(s: &str) -> Result<Agent, String> {
    s.parse().map_err(|e: hangar_core::UnknownVariant| e.to_string())
}

fn parse_input(s: &str) -> Result<(String, String), String> {
    s.split_once('=').map(|(k, v)| (k.trim().to_string(), v.to_string())).ok_or_else(|| format!("`{s}` is not name=value"))
}

#[tokio::main]
async fn main() -> Result<()> {
    // Before anything is started: whether SIGHUP is ignored is read now, so that registering the stop signals later
    // (while a run's AI tool already works) waits for nothing.
    hangar_server::note_startup_signals();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_env("HANGAR_LOG").unwrap_or_else(|_| "info".into()))
        .with_target(false)
        // stdout belongs to commands' output (and `approve-mcp`'s protocol).
        .with_writer(std::io::stderr)
        .init();
    let cli = Cli::parse();
    // Whether the owner named the home (`--home` or `HANGAR_HOME`): an upgrade of the menu bar app keeps its own otherwise.
    let home_given = cli.home.is_some();
    let home = hangar_core::layout::absolute(cli.home.unwrap_or_else(hangar_core::layout::default_home));
    match cli.command {
        Command::Serve { listen, open } => serve(home, listen, open).await,
        Command::Open { print, rotate, page } => open(&home, print, rotate, page.as_deref()).await,
        Command::App { command } => app(&home, home_given, command).await,
        Command::Init { yes, no_setup } => init(&home, yes, no_setup).await,
        Command::Check { fix, yes } => check(home, fix, yes).await,
        Command::Verify { tool } => verify(home, tool).await,
        Command::Catalog { json } => catalog(home, json).await,
        Command::Run { automation, inputs } => run(home, &automation, inputs).await,
        Command::Eval { automation, names, accept, list } => {
            let failed = eval(home, &automation, &names, accept, list).await?;
            if failed {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Profile { command } => profile(&home, command).await,
        Command::Friction { command } => friction(&home, command).await,
        Command::Import { file, id, accept, not_secret, pick } => {
            use std::io::IsTerminal as _;
            let interactive = std::io::stdin().is_terminal() && accept.is_empty();
            let args = import::Args { file, id, accept, not_secret, pick, interactive };
            import::in_home(&home, &mut std::io::stdin().lock(), &mut std::io::stdout(), &args).await
        }
        Command::Export { id, out, with_evals, not_secret } => export(&home, &id, out.as_deref(), with_evals, not_secret).await,
        Command::Test { dir, listen, no_open, no_serve } => test(dir, listen, !no_open, !no_serve).await,
        Command::Docs { topic } => print_docs(topic.as_deref()),
        Command::Skills { command } => skills(command),
        Command::FakeClaude { args } => Ok(fake_agent::run_claude(&args)?),
        Command::FakeCodex { args } => Ok(fake_agent::run_codex(&args)?),
        Command::FakeAgy { args } => Ok(fake_agent::run_agy(&args)?),
        Command::ApproveMcp { expect, log } => Ok(hangar_engine::approver::serve(&expect, &log)?),
        Command::ProbeMcp { dir } => Ok(hangar_engine::probe::serve_marks(&dir)?),
        Command::ToolsMcp { spec } => Ok(hangar_engine::tools::serve(&spec).await?),
        Command::KnowledgeMcp { spec } => Ok(hangar_engine::kindex::serve(&spec).await?),
    }
}

/// Where the menu bar app is looked for: `~/Applications` on a Mac (where `hangar app install` puts it); elsewhere nowhere,
/// so the console shows no card for it.
fn applications_dir() -> Option<PathBuf> {
    cfg!(target_os = "macos").then(|| std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join("Applications"))
}

/// Open the gate for `tool` (the audit entry is written first) and say whether it was shut.
async fn clear_gate(home: &std::path::Path, tool: Agent, out: &mut dyn std::io::Write) -> Result<()> {
    let engine = Engine::builder(home).build().with_context(|| format!("cannot open {}", home.display()))?;
    if engine.clear_app_channel_gate(tool).await? {
        writeln!(
            out,
            "Opened the menu bar app's gate for {}. Verify it again when you can: the line decides it from then on.",
            tool.name()
        )?;
    } else {
        writeln!(out, "The menu bar app's gate was not shut for {}.", tool.name())?;
    }
    Ok(())
}

/// What `hangar app clear-gate` asks before it opens a gate: a terminal on stdin (so nothing without one, a program a run
/// started, say, can open it) and the tool's name typed back.
fn confirm_clear_gate(tool: Agent, terminal: bool, input: &mut dyn std::io::BufRead) -> Result<()> {
    if !terminal {
        bail!("`hangar app clear-gate` needs a terminal: run it yourself in one");
    }
    println!(
        "This opens the menu bar app's gate for {0}, which failed the check that a run cannot get the app's session. Type {1} to go on:",
        tool.name(),
        tool.as_str()
    );
    let mut line = String::new();
    input.read_line(&mut line)?;
    if line.trim() != tool.as_str() {
        bail!("not confirmed: nothing was changed");
    }
    Ok(())
}

/// `hangar app` (#91).
async fn app(home: &std::path::Path, home_given: bool, command: AppCommand) -> Result<()> {
    let options = |into: Option<PathBuf>, out: Option<PathBuf>, app_name: String, if_installed: bool| -> Result<menubar::Options> {
        let exe = std::env::current_exe().and_then(std::fs::canonicalize).context("cannot find this program's own path")?;
        menubar::Options::build(
            home,
            std::env::var_os("HOME").map(PathBuf::from),
            exe,
            into,
            out,
            app_name,
            if_installed,
            hangar_core::layout::absolute,
        )
    };
    match command {
        AppCommand::Connect { app_version } => println!("{}", app_connect(home, &app_version).await?),
        AppCommand::Install { if_installed, out, into, app_name } => {
            let o = options(into, out, app_name, if_installed)?;
            menubar::run_install(&menubar::System, o, home_given, &mut std::io::stdout())?;
        }
        AppCommand::ClearGate { tool } => {
            confirm_clear_gate(tool, std::io::IsTerminal::is_terminal(&std::io::stdin()), &mut std::io::stdin().lock())?;
            clear_gate(home, tool, &mut std::io::stdout()).await?;
        }
        AppCommand::Remove => {
            let o = options(None, None, menubar::APP_NAME.to_string(), false)?;
            let had_session = hangar_engine::authority::app_session(home);
            let outcome = menubar::remove(&menubar::System, &o);
            if let Some(s) = had_session {
                // The session ended with the app (whatever became of its folder): said in the audit log, as its minting was.
                let engine = Engine::builder(home).build().with_context(|| format!("cannot open {}", home.display()))?;
                engine.note_app_session("auth.app_removed", &s.label).await;
            }
            println!("{}", menubar::remove_report(outcome?, &o.target()));
        }
        AppCommand::Status => {
            let o = options(None, None, menubar::APP_NAME.to_string(), false)?;
            menubar::run_status(&menubar::System, &o, &mut std::io::stdout())?;
        }
    }
    Ok(())
}

/// What `hangar app connect` prints. Hangar stopped: only the version and the shortcut (read from `hangar.yaml`, so
/// the app knows it before Hangar runs). Running: also where it listens and a new session token for the app, which
/// replaces the one it held. Refused, with the tools to verify again, while a tool failed Verify safety's
/// `app-channel` line. The first writes are the engine's and the session's: a caller that may not write in the home stops there.
async fn app_connect(home: &std::path::Path, app_version: &str) -> Result<Value> {
    let settings = hangar_core::Registry::load(home).settings;
    let mut out = serde_json::json!({ "serving": false, "version": env!("CARGO_PKG_VERSION"), "capture_hotkey": settings.capture_hotkey });
    if !hangar_engine::authority::is_serving(home) {
        return Ok(out);
    }
    let engine = Engine::builder(home).build().with_context(|| format!("cannot open {}", home.display()))?;
    let failed = engine.app_channel_failed().await;
    if !failed.is_empty() {
        // Said as an answer, not an error: the app shows which tool to verify again. No session is made.
        out["serving"] = Value::Bool(true);
        out["refused"] = serde_json::json!(failed);
        return Ok(out);
    }
    let before = hangar_engine::authority::app_session(home).map(|s| s.label);
    let token = hangar_engine::authority::connect_app(home, app_version)
        .with_context(|| format!("cannot write the app's session in {}", home.display()))?;
    // Audited when there was no app session or its label changed (not on every restart of the app).
    if let Some(now) = hangar_engine::authority::app_session(home).map(|s| s.label).filter(|l| before.as_ref() != Some(l)) {
        engine.note_app_session("auth.app_connected", &now).await;
    }
    out["serving"] = Value::Bool(true);
    out["listen"] = Value::String(hangar_engine::authority::serving(home).unwrap_or(settings.listen));
    out["token"] = Value::String(token);
    Ok(out)
}

/// `hangar friction` (#41).
async fn friction(home: &std::path::Path, command: FrictionCommand) -> Result<()> {
    let engine = Engine::builder(home).build().with_context(|| format!("cannot open {}", home.display()))?;
    match command {
        FrictionCommand::Export { csv, json: _, out } => {
            let format = if csv { hangar_engine::friction::Format::Csv } else { hangar_engine::friction::Format::Json };
            let done = engine.friction_export(format, out.as_deref()).await?;
            println!("Exported {} events to {}", done.events, done.path.display());
            Ok(())
        }
    }
}

/// `hangar export` (#89).
async fn export(home: &std::path::Path, id: &str, out: Option<&std::path::Path>, with_evals: bool, not_secret: Vec<String>) -> Result<()> {
    let engine = Engine::builder(home).build().with_context(|| format!("cannot open {}", home.display()))?;
    let opts = hangar_engine::bundle::ExportOptions { with_evals, not_secret: not_secret.into_iter().collect() };
    let report = engine.export_preview(id, &opts).map_err(|e| anyhow::anyhow!("{}", plain(&e.to_string())))?;
    if let Some(r) = &report.refused {
        anyhow::bail!("not exported: {}", plain(&r.message));
    }
    if !report.findings.is_empty() {
        for f in &report.findings {
            eprintln!("  {} (key {})", plain(&f.describe()), f.key);
        }
        anyhow::bail!(
            "not exported: the strings above look random, like a key. If one is not a secret, run again with --not-secret <KEY> for it"
        );
    }
    let done = engine.export_automation(id, &opts, out).await.map_err(|e| anyhow::anyhow!("{}", plain(&e.to_string())))?;
    for w in &done.warnings {
        eprintln!("warning: {}", plain(w));
    }
    println!("Exported {id} ({} files) to {}", done.files, done.path.display());
    Ok(())
}

/// `hangar profile` (#17).
async fn profile(home: &std::path::Path, command: Option<ProfileCommand>) -> Result<()> {
    let engine = Engine::builder(home).build().with_context(|| format!("cannot open {}", home.display()))?;
    let view = match command {
        None => engine.profile(),
        Some(ProfileCommand::Set { key, value, ty, description }) => {
            let ty = ty.map(|t| t.parse::<hangar_core::profile::ValueType>()).transpose().map_err(|e| anyhow::anyhow!("--type: {e}"))?;
            let create = !engine.registry().profile.values.contains_key(&key);
            let v = engine.set_profile_value(&key, &value, ty, description.as_deref(), create).await?;
            println!("{} {key} in {}.", if create { "Added" } else { "Changed" }, v.file);
            v
        }
        Some(ProfileCommand::Unset { key }) => {
            let v = engine.remove_profile_value(&key).await?;
            println!("Removed {key} from {}.", v.file);
            v
        }
        Some(ProfileCommand::Suggest) => {
            let hints = engine.profile_hints();
            if hints.is_empty() {
                println!("No address is written out in more than one definition.");
            }
            for h in hints {
                match &h.key {
                    Some(k) => println!("{}: already {{{{profile.{k}}}}}; written out in {}", h.literal, h.files.join(", ")),
                    None => println!(
                        "{}: written out in {}\n  hangar profile set {} {} --type email",
                        h.literal,
                        h.files.join(", "),
                        h.suggested,
                        h.literal
                    ),
                }
            }
            return Ok(());
        }
    };
    if view.values.is_empty() {
        println!("No profile values yet. Add one: hangar profile set email you@example.org --type email");
    }
    for v in &view.values {
        let used: Vec<String> = v.uses.iter().map(|u| format!("{} ({})", u.owner, u.field)).collect();
        println!("{:<16} {:<32} {:<7} {}", v.key, v.value, v.ty, if used.is_empty() { "not used".to_string() } else { used.join(", ") });
    }
    for (key, uses) in &view.missing {
        let who: Vec<String> = uses.iter().map(|u| format!("{} ({})", u.owner, u.field)).collect();
        println!("missing: {{{{profile.{key}}}}} is used by {} but not in {}", who.join(", "), view.file);
    }
    for p in &view.problems {
        println!("problem: {}: {}", plain(&p.file), plain(&p.message));
    }
    Ok(())
}

/// Open the browser at the sign-in link `url` without putting it in any argument list, which
/// other local users can read with `ps` (#40 Z2-F02): the browser is given a private page that
/// forwards to it, removed once the code is spent or replaced. On macOS the page is opened in
/// the default browser by its bundle id, since the system would hand an `.html` file to whatever
/// opens those. Under WSL the page goes to the Windows browser (`hangar_engine::opener`), by the page's path only,
/// and is removed after 30 seconds (#81). Says whether a browser was started.
async fn open_signin(home: &std::path::Path, url: &str) -> Result<bool> {
    let page = hangar_engine::authority::redirect_page(home, url).context("cannot write the sign-in page")?;
    if hangar_core::wsl::detect().is_wsl() {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let opened = hangar_engine::opener::open_on_wsl(&page, &path, Some(hangar_engine::opener::PAGE_LIFETIME_SECS)).await;
        if opened == hangar_engine::opener::Opened::Explorer {
            println!("{}", hangar_engine::opener::EXPLORER_NOTE);
        }
        return Ok(opened.started());
    }
    let status = if cfg!(target_os = "macos") {
        let browser = default_browser().await;
        tokio::process::Command::new("open").arg("-b").arg(&browser).arg(&page).status().await
    } else {
        tokio::process::Command::new("xdg-open").arg(&page).status().await
    };
    Ok(status.is_ok_and(|s| s.success()))
}

/// The macOS default browser's bundle id (Safari when none was chosen).
async fn default_browser() -> String {
    let plist = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Library/Preferences/com.apple.LaunchServices/com.apple.launchservices.secure.plist");
    let out = tokio::process::Command::new("/usr/bin/plutil").args(["-convert", "json", "-o", "-"]).arg(&plist).output().await;
    out.ok()
        .filter(|o| o.status.success())
        .and_then(|o| hangar_engine::authority::browser_of(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_else(|| "com.apple.Safari".to_string())
}

/// Said when no browser could be started for the sign-in page.
const NO_BROWSER: &str = "Could not open a browser: run `hangar open --print` and paste the link into one.";

/// `hangar open`: a one-time sign-in link for the running app (#10).
async fn open(home: &std::path::Path, print: bool, rotate: bool, page: Option<&str>) -> Result<()> {
    if rotate {
        let engine = Engine::builder(home).build().with_context(|| format!("cannot open {}", home.display()))?;
        let n = engine.rotate_sessions("me").await?;
        println!("Signed {n} browser session(s) out. Run `hangar open` to sign this one back in.");
        return Ok(());
    }
    // A link to nothing is no link: say so before a code is written or a browser opened (#40 Y4-F05).
    if !hangar_engine::authority::is_serving(home) {
        bail!("Hangar is not running: start it with `hangar serve`");
    }
    let listen = match hangar_engine::authority::serving(home) {
        Some(l) => l,
        None => hangar_core::Registry::load(home).settings.listen,
    };
    let code = hangar_engine::authority::new_code(home).with_context(|| format!("cannot write the sign-in code in {}", home.display()))?;
    // The page is one of a fixed few: the link carries it after the code, and the page reads it back by the same list.
    let to = page.map(|p| format!("&to={p}")).unwrap_or_default();
    let url = format!("http://{listen}/#auth={code}{to}");
    if print {
        println!("{url}");
    } else {
        println!("Opening Hangar at http://{listen} (the link works once, for 30 seconds).");
        if !open_signin(home, &url).await? {
            println!("{NO_BROWSER}");
        }
    }
    Ok(())
}

async fn serve(home: PathBuf, listen: Option<SocketAddr>, open: bool) -> Result<()> {
    // One Hangar per home, before anything is recovered (#40 X1-F03).
    let _lock = hangar_engine::authority::lock_home_patiently(&home)?;
    // What the last run left behind (a crash keeps no cleanup): nothing answers there now.
    hangar_engine::authority::stopped(&home);
    // Recovery fails every run left `running`: not while a foreground run or eval works (#40 Y4-F02).
    let recovering = hangar_engine::authority::recovery_gate(&home)?;
    let engine = Engine::builder(&home)
        .auto_describe(true)
        .analyse(true)
        .evals_on_change(true)
        .watch_disk(true)
        .applications_dir(applications_dir())
        .build()
        .with_context(|| format!("cannot open {}", home.display()))?;
    let addr = match listen {
        Some(a) => a,
        None => engine.registry().settings.listen.parse().context("`listen` in hangar.yaml is not a valid address")?,
    };
    // A refused address changes nothing: not a run recovered, not an alert sent (#40 Y4-F09).
    if !addr.ip().is_loopback() {
        bail!("Hangar only listens on a loopback address (got {addr})");
    }
    // Nor one another process holds: the address is taken before any run is recovered or alert sent (#88 A08-F005).
    let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("cannot listen on {addr}"))?;
    // Before anything runs: runs left "running" by the last shutdown are over.
    let recovered = engine.recover().await?;
    drop(recovering);
    // What a stopped Hangar had claimed is put back before the scheduler can run a pass that holds it (#71 review); the
    // alerts it left waiting for a channel (#26) are then sent in the background.
    engine.prepare_alerts().await;
    let resumer = engine.clone();
    tokio::spawn(async move {
        let n = resumer.send_pending_alerts().await;
        if n > 0 {
            tracing::info!("sent {n} alert(s) left waiting by the last shutdown");
        }
    });
    if recovered > 0 {
        tracing::warn!("{recovered} run(s) were interrupted by the last shutdown and are marked failed");
    }
    start_bound(engine, listener, open).await
}

/// Start the scheduler and health checks, and serve until stopped.
async fn start(engine: Engine, addr: SocketAddr, open: bool) -> Result<()> {
    if !addr.ip().is_loopback() {
        bail!("Hangar only listens on a loopback address (got {addr})");
    }
    // The address is taken before anything starts: a start that cannot have it has begun no run and no chat (#88 A08-F005).
    let listener = tokio::net::TcpListener::bind(addr).await.with_context(|| format!("cannot listen on {addr}"))?;
    start_bound(engine, listener, open).await
}

/// [`start`] on an address already taken.
async fn start_bound(engine: Engine, listener: tokio::net::TcpListener, open: bool) -> Result<()> {
    // Every served Hangar (the demo too) records what it starts (#21).
    engine.record_children();
    let reg = engine.registry();
    let addr = listener.local_addr().context("the address Hangar listens on")?;
    for p in &reg.problems {
        tracing::warn!("{}: {}", p.file, p.message);
    }
    engine.spawn_scheduler();
    // Telegram and Slack connections for the chats set up to decide drafts (#43): outbound only.
    engine.spawn_chat();
    engine.describe_in_background();
    engine.index_all_in_background();
    engine.evals_in_background();
    let checker = engine.clone();
    tokio::spawn(async move {
        checker.health_all().await;
    });
    if open {
        let home = engine.layout().root().to_path_buf();
        tokio::spawn(async move {
            // After the server is up (it clears any old code when it starts).
            tokio::time::sleep(Duration::from_millis(400)).await;
            // The address it bound (`--listen 127.0.0.1:0` picks a free port).
            let listen = hangar_engine::authority::serving(&home).unwrap_or_else(|| addr.to_string());
            match hangar_engine::authority::new_code(&home) {
                Ok(code) => match open_signin(&home, &format!("http://{listen}/#auth={code}")).await {
                    Ok(true) => {}
                    Ok(false) => tracing::warn!("{NO_BROWSER}"),
                    Err(e) => tracing::warn!("could not open the browser: {e}"),
                },
                Err(e) => tracing::warn!("could not make a sign-in link: {e}"),
            }
        });
    }
    let served = hangar_server::serve_bound(engine.clone(), listener).await;
    hangar_engine::authority::stopped(engine.layout().root());
    // Stopped by Ctrl+C or SIGTERM: runs end `cancelled` here, not as crashes; a server that failed leaves none behind either.
    let stopped = engine.stop_all_runs(Duration::from_secs(10)).await;
    if stopped > 0 {
        tracing::info!("stopped {stopped} running run(s)");
    }
    served?;
    Ok(())
}

async fn test(dir: Option<PathBuf>, listen: SocketAddr, open: bool, serve: bool) -> Result<()> {
    if !listen.ip().is_loopback() {
        bail!("Hangar only listens on a loopback address (got {listen})");
    }
    let dir = match dir {
        Some(d) => d,
        None => {
            // A new folder only this user can open, named unpredictably and
            // created here (never one that someone else made first).
            let d = std::env::temp_dir().join(format!("hangar-test-{}", hangar_core::model::new_id()));
            std::fs::DirBuilder::new().mode(0o700).create(&d).with_context(|| format!("cannot create {}", d.display()))?;
            d
        }
    };
    let exe = std::env::current_exe().context("cannot find this hangar binary")?;
    demo::write_home(&dir, &exe, listen)?;
    let engine = Engine::builder(&dir)
        .auto_describe(serve)
        .analyse(serve)
        .evals_on_change(serve)
        // The demo is not the owner's Hangar: no menu bar app card or row for whatever is installed, unless the walkthrough points
        // it at a folder of its own.
        .applications_dir(std::env::var_os("HANGAR_TEST_APPLICATIONS_DIR").map(PathBuf::from))
        // Offline: alerts to a channel set up in the demo are recorded, never sent (#26).
        .alert_sender(std::sync::Arc::new(hangar_engine::alerts::RecordingSender::answering(200)))
        // The same for Telegram and Slack: offers are recorded in the demo folder, never posted (#43).
        .chat_kit(hangar_engine::chat::ChatKit::recording(&dir.join("state"), hangar_engine::kremote::system_resolver()))
        .build()
        .with_context(|| format!("cannot open {}", dir.display()))?;
    println!("Seeding the demo…");
    let seeded = demo::seed(&engine, serve).await?;
    print!("{}", demo::summary(&dir, &seeded));
    if !serve {
        println!("Serve it with: hangar --home {} serve --listen {listen} --open", dir.display());
        return Ok(());
    }
    println!("Serving it on http://{listen} (Ctrl+C to stop; your real Hangar is untouched).");
    // Held like `serve` does: it is what tells `hangar open` that a Hangar is running here (#40 Y4-F05).
    let _lock = hangar_engine::authority::lock_home(&dir)?;
    start(engine, listen, open).await
}

fn print_docs(topic: Option<&str>) -> Result<()> {
    match topic {
        None => println!("Topics (hangar docs <topic>, or `all`):\n{}", docs::topics()),
        Some("all") => println!("{}", docs::section(None)?),
        Some(t) => println!("{}", docs::section(Some(t))?),
    }
    Ok(())
}

fn skills(command: SkillsCommand) -> Result<()> {
    match command {
        SkillsCommand::List => {
            for (name, text) in docs::SKILLS {
                println!("{name}\n  {}\n", docs::skill_description(text));
            }
            println!("Install them with: hangar skills install");
        }
        SkillsCommand::Install { to, force } => {
            let targets = match to {
                Some(d) => vec![(d, "the AI tool that reads this folder")],
                None => skill_folders(&std::env::var_os("HOME").map(PathBuf::from).context("HOME is not set; pass --to")?),
            };
            for (dir, tools) in targets {
                println!("For {tools}, in {}:", dir.display());
                for (name, written) in docs::install_skills(&dir, force)? {
                    if written {
                        println!("  installed {name}");
                    } else {
                        println!("  kept {name} (you edited it; --force replaces it)");
                    }
                }
            }
            println!("\nNew sessions pick them up. They read formats from `hangar docs`, so they stay in step with this binary.");
        }
    }
    Ok(())
}

/// Where each AI tool loads a user's skills (checked 2026-12-21): the shared `~/.agents/skills`
/// for Codex and Antigravity, and `~/.claude/skills` for Claude Code.
fn skill_folders(home: &std::path::Path) -> Vec<(PathBuf, &'static str)> {
    vec![(home.join(".agents/skills"), "Codex and Antigravity"), (home.join(".claude/skills"), "Claude Code")]
}

async fn init(home: &std::path::Path, yes: bool, no_setup: bool) -> Result<()> {
    let written = starter::write(home)?;
    println!("Hangar home: {}", home.display());
    if written.is_empty() {
        println!("Nothing to do; every starter file already exists.");
    } else {
        for f in written {
            println!("  created {f}");
        }
    }
    // Finding and trying start the owner's AI tools, so they run only where someone is there to
    // answer (a terminal), or when asked for with --yes.
    if no_setup || !(yes || std::io::IsTerminal::is_terminal(&std::io::stdin())) {
        println!(
            "\nNext: `hangar check`, then `hangar serve --open` (its first-run page finds your AI tools and tries a few starters), or `hangar init --yes` here."
        );
        return Ok(());
    }
    let engine = Engine::builder(home).build().with_context(|| format!("cannot open {}", home.display()))?;
    first_run::run(&engine, &mut std::io::stdin().lock(), &mut std::io::stdout(), yes).await
}

async fn check(home: PathBuf, fix: bool, yes: bool) -> Result<()> {
    let engine = Engine::builder(&home).build()?;
    if fix {
        fix_definitions(&engine, yes).await;
    }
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
        for p in engine.problem_views(None) {
            println!("  ✗ {}: {}", plain(&p.problem.file), plain(&p.problem.message));
            if let Some(f) = &p.fix {
                println!("      fix: {} (hangar check --fix applies it)", plain(f));
            }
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
            println!("  {mark} {}: {}", plain(&c.label), plain(&c.detail));
            if let (Some(r), true) = (&c.remedy, c.status >= CheckStatus::Warn) {
                println!("      fix: {}", plain(r));
            }
        }
        worst = worst.max(report.status);
    }
    if worst == CheckStatus::Fail || !reg.problems.is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

/// `check --fix`: apply Hangar's own fix to every problem that has one,
/// printing each change. A fix that touches more than wording is only shown
/// without `yes`.
async fn fix_definitions(engine: &Engine, yes: bool) {
    // One fix per file: its chain clears every problem it can, so the file's
    // other problems are done with it (or still there, and shown by the check).
    let mut done_files = std::collections::BTreeSet::new();
    for p in engine.problem_views(None) {
        if p.fix.is_none() || !done_files.insert(p.problem.file.clone()) {
            continue;
        }
        let file = &p.problem.file;
        // All of it is text from the owner's files (or from a hostile one in a pack): what is read before a fix is trusted
        // goes through `plain`, as everything `check` prints does.
        let shown = plain(file);
        let v = match engine.fix_preview(file, &p.key).await {
            Ok(v) if !v.fixes.is_empty() => v,
            Ok(_) => continue,
            Err(e) => {
                println!("✗ {shown}: {}", plain(&e.to_string()));
                continue;
            }
        };
        let diff: String = v
            .diff
            .iter()
            .map(|[op, t]| if op == "@" { format!("    {}\n", plain(t)) } else { format!("    {} {}\n", plain(op), plain(t)) })
            .collect();
        let fixes = plain(&v.fixes.join(", then "));
        if (v.access || v.warning.is_some()) && !yes {
            // Either the changed lines are not wording, or the whole file goes live with the fix and brings more than words
            // into the runs that link it (#74): both are the owner's to read first.
            let why = plain(&v.warning.clone().unwrap_or_else(|| "it touches more than wording".to_string()));
            println!("! {shown}: not applied, {why} ({fixes}):\n{diff}  Read it, then run hangar check --fix --yes.");
            continue;
        }
        match engine.apply_fix(file, &p.key, &v.hash, None).await {
            Ok(done) => {
                println!("✓ {shown}: {fixes}\n{diff}");
                if let Some(left) = done.left {
                    println!("  still: {}", plain(&left));
                }
            }
            Err(e) => println!("✗ {shown}: {}", plain(&e.to_string())),
        }
    }
}

async fn catalog(home: PathBuf, json: bool) -> Result<()> {
    let engine = Engine::builder(&home).build()?;
    let entries = engine.catalog().await;
    if json {
        println!("{}", serde_json::to_string_pretty(&entries)?);
        return Ok(());
    }
    let mut kind = "";
    for e in &entries {
        if e.kind != kind {
            kind = e.kind;
            let heading = match kind {
                "automation" => "Automations",
                "skill" => "Skills",
                "guideline" => "Guidelines",
                _ => "Knowledge packs",
            };
            println!("\n{heading}");
        }
        let id = match &e.automation {
            Some(a) => format!("{} (local to {a})", e.id),
            None => e.id.clone(),
        };
        let desc = if e.description.is_empty() { "(no description yet)" } else { e.description.as_str() };
        println!("  {id}: {desc}");
        let mut facts: Vec<String> = Vec::new();
        if let (Some(t), Some(a)) = (e.trigger, &e.agent) {
            facts.push(format!("{t} · {a}"));
        }
        if let Some(l) = &e.lifecycle {
            facts.push(format!("lifecycle: {l}"));
        }
        if !e.used_by.is_empty() && e.automation.is_none() {
            facts.push(format!("used by {}", e.used_by.join(", ")));
        }
        if !e.tags.is_empty() {
            facts.push(e.tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" "));
        }
        if !facts.is_empty() {
            println!("      {}", facts.join(" · "));
        }
    }
    Ok(())
}

/// The longest a foreground command waits for the background work its runs started (alert deliveries, the checks of
/// where drafts go) before it exits.
const FOREGROUND_DRAIN: Duration = Duration::from_secs(120);

async fn verify(home: PathBuf, tool: Option<Agent>) -> Result<()> {
    let engine = Engine::builder(&home).build()?;
    if let Some(agent) = tool {
        // It starts the AI tool: recorded, so a restart stops it if this process is killed (#88 T10-F012).
        engine.begin_foreground().await;
        println!("Verifying {} (one short run in {}) …", agent.name(), home.join("state/verify").join(agent.as_str()).display());
        let v = engine.verify_agent(agent).await?;
        for c in &v.checks {
            let mark = match c.status {
                CheckStatus::Pass => "✓",
                CheckStatus::Skip => "–",
                CheckStatus::Warn => "!",
                CheckStatus::Fail => "✗",
            };
            println!("  {mark} {}: {}", plain(&c.label), plain(&c.detail));
        }
        println!(
            "{} {}: {}",
            agent.name(),
            v.version,
            if v.passed { "passed" } else { "FAILED; Hangar will not run it until this passes" }
        );
        engine.drain_background(FOREGROUND_DRAIN).await;
        if !v.passed {
            std::process::exit(1);
        }
        return Ok(());
    }
    for s in engine.agent_statuses(true).await {
        let default = if s.default { " (default)" } else { "" };
        let version = s.info.version.as_deref().unwrap_or("-");
        println!("\n{}{default}: {} · version {version}", s.name, s.status.replace('_', " "));
        if let Some(p) = &s.problem {
            println!("  {}", plain(p));
        }
        for r in &s.enforce {
            let mark = match r.status {
                CheckStatus::Pass => "✓",
                CheckStatus::Skip => "–",
                CheckStatus::Warn => "!",
                CheckStatus::Fail => "✗",
            };
            println!("  {mark} {}: {}", plain(r.label), plain(&r.how));
        }
    }
    println!("\nRun `hangar verify <tool>` to check one on this machine.");
    Ok(())
}

async fn run(home: PathBuf, automation: &str, inputs: Vec<(String, String)>) -> Result<()> {
    // Ctrl+C, SIGTERM or SIGHUP stops the run and its tool, as it does under `serve` (#40 Y4-F03): the tool is in its own
    // process group, so the terminal's signal reaches only this process. Registered before anything is started, so no
    // signal meets the default action while the tool already works (#88 review, life3-1).
    let stop = hangar_server::signal();
    // Registered for as long as it works, so `serve` does not recover it away (#40 Y4-F02).
    let _working = hangar_engine::authority::hold_foreground(&home).await?;
    let engine = Engine::builder(&home).watch_disk(true).build()?;
    engine.begin_foreground().await;
    let inputs: Map<String, Value> = inputs.into_iter().map(|(k, v)| (k, Value::String(v))).collect();
    let run = engine.start_run(automation, StartRun { via: Some("cli"), ..StartRun::manual(inputs) }).await?;
    println!("Run {} started: {}", run.id, plain(&run.title));
    let mut stop = std::pin::pin!(stop);
    let mut stopped = false;
    let run = loop {
        let r = engine.store().get_run(&run.id).await?;
        if r.status.is_terminal() && !engine.is_active(&r.id) || stopped {
            break r;
        }
        tokio::select! {
            () = &mut stop => {
                println!("Stopping the run …");
                engine.stop_all_runs(Duration::from_secs(10)).await;
                stopped = true;
            }
            () = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
    };
    // The alerts it raised and the checks of its drafts' recipients are finished here: this process is all there is to
    // finish them, and a claim left to lapse would wait out its lease (#88 T06-F005, T02-F005).
    engine.drain_background(if stopped { Duration::from_secs(10) } else { FOREGROUND_DRAIN }).await;
    println!("Status: {} ({})", run.status, run.closure);
    if let Some(s) = &run.summary {
        println!("\n{}", terminal_safe(s));
    }
    if let Some(e) = &run.error {
        println!("\nError: {}", plain(e));
    }
    let items = engine.store().list_items(hangar_store::ItemFilter { run_id: Some(run.id.clone()), ..Default::default() }).await?;
    if !items.is_empty() {
        println!("\nAction items:");
        for i in items {
            println!("  [{}] {} ({}, {})", i.status, plain(&i.title), i.priority, plain(&i.owner.to_string()));
        }
    }
    if run.status != hangar_core::enums::RunStatus::Succeeded {
        std::process::exit(1);
    }
    Ok(())
}

/// `hangar eval`: run the evals and print each with its checks and what
/// changed from the baseline. Returns whether any failed.
async fn eval(home: PathBuf, automation: &str, names: &[String], accept: bool, list: bool) -> Result<bool> {
    // Ctrl+C, SIGTERM or SIGHUP stops the evals' runs and their tools (#40 Y4-F03); registered before they start.
    let stop = hangar_server::signal();
    // Registered for as long as it works, so `serve` does not recover it away (#40 Y4-F02).
    let _working = hangar_engine::authority::hold_foreground(&home).await?;
    let engine = Engine::builder(&home).watch_disk(true).build()?;
    // Its runs start the AI tool: recorded, so a restart stops what a killed eval leaves (#88 T10-F012).
    engine.begin_foreground().await;
    let view = engine.evals_view(automation).await?;
    if list {
        if view.evals.is_empty() {
            println!("{automation} has no evals: add files to automations/{automation}/evals/ (see `hangar docs automation`).");
        }
        for e in &view.evals {
            println!("{}  {}", e.name, plain(&e.description));
            for p in &e.problems {
                println!("    problem: {}", plain(p));
            }
        }
        return Ok(false);
    }
    let n = view.evals.iter().filter(|e| e.problems.is_empty() && (names.is_empty() || names.contains(&e.name))).count();
    let cost = if view.capped {
        format!("up to ${:.2} ({n} × ${:.2})", view.cap_usd * n as f64, view.cap_usd)
    } else {
        "no cost cap (this tool has none)".into()
    };
    println!("Running {n} eval(s) of {automation}: {cost}. Nothing they draft is acted on; connectors are read-only.");
    if !view.dropped_tools.is_empty() {
        println!("Not granted to evals: {}.", view.dropped_tools.join(", "));
    }
    if !view.programs.is_empty() {
        println!("It can still run {}: an eval event that names a real thread or PR lets them act on it.", view.programs.join(", "));
    }
    let set = engine.start_evals(automation, names, "me").await?;
    let set = tokio::select! {
        set = engine.wait_for_evals(&set.id) => set?,
        () = stop => {
            println!("Stopping the evals …");
            engine.stop_all_runs(Duration::from_secs(10)).await;
            tokio::time::timeout(Duration::from_secs(10), engine.wait_for_evals(&set.id))
                .await
                .map_err(|_| anyhow::anyhow!("stopped before the evals finished"))??
        }
    };
    let view = engine.evals_view(automation).await?;
    for r in &set.results {
        let ok = r.checks.iter().filter(|c| c.ok).count();
        println!("{} {}  ({ok} of {})", if r.passed { "✓" } else { "✗" }, r.name, r.checks.len());
        if let Some(p) = &r.problem {
            println!("    {}", plain(p));
        }
        for c in r.checks.iter().filter(|c| !c.ok) {
            println!("    ✗ {}: {}", plain(&c.what), plain(&c.seen));
        }
        let changes = view.evals.iter().find(|e| e.name == r.name).map(|e| e.changes.clone()).unwrap_or_default();
        if !changes.is_empty() {
            println!("    changed from the baseline:");
            for (op, line) in changes {
                println!("      {op} {}", plain(&line));
            }
        }
    }
    let cost = set.cost_usd.map(|c| format!(" · ${c:.2}")).unwrap_or_default();
    println!(
        "
{} of {} passed{cost} · {}",
        set.passed(),
        set.results.len(),
        set.status
    );
    if let Some(e) = &set.error {
        println!("Stopped: {}", plain(&e.to_string()));
    }
    if accept {
        engine.accept_evals(&set.id, "me").await?;
        println!("This set is now the baseline.");
    }
    engine.drain_background(FOREGROUND_DRAIN).await;
    Ok(set.passed() < set.results.len())
}

/// Text a run wrote, for the terminal: hidden and bidirectional characters dropped (`strip_hidden`), then control characters.
fn plain(s: &str) -> String {
    hangar_core::kindex::strip_hidden(s).chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect()
}

/// Outside text for the terminal (#8): control characters (escape sequences
/// that could rewrite the screen or the title) are dropped; newlines and tabs stay.
#[allow(clippy::disallowed_methods)]
fn terminal_safe(s: &hangar_core::outside::Outside<String>) -> String {
    plain(s.inspect_unchecked())
}

#[cfg(test)]
mod terminal_tests {
    #[test]
    fn escape_sequences_never_reach_the_terminal() {
        let s = hangar_core::outside::Outside::new("ok\u{1b}]0;pwned\u{7}\n\tdone\u{1b}[2J".to_string());
        assert_eq!(super::terminal_safe(&s), "ok]0;pwned\n\tdone[2J");
    }

    #[test]
    fn hidden_and_bidi_characters_never_reach_the_terminal() {
        assert_eq!(super::plain("a\u{202e}b\u{200b}c\u{1b}[2J\n"), "abc[2J\n");
        let s = hangar_core::outside::Outside::new("x\u{202e}y".to_string());
        assert_eq!(super::terminal_safe(&s), "xy");
    }
}

#[cfg(test)]
mod clear_gate_tests {
    use super::*;

    #[tokio::test]
    async fn clearing_the_gate_says_whether_it_was_shut() {
        let t = tempfile::tempdir().expect("tempdir");
        let mut said = Vec::new();
        clear_gate(t.path(), Agent::Codex, &mut said).await.expect("clears");
        assert!(String::from_utf8(said).expect("utf8").contains("was not shut for Codex"));
        let engine = Engine::builder(t.path()).build().expect("engine");
        engine.store().set_app_value(&hangar_engine::agents::app_channel_key(Agent::Codex), &serde_json::json!(true)).await.expect("flag");
        drop(engine);
        let mut said = Vec::new();
        clear_gate(t.path(), Agent::Codex, &mut said).await.expect("clears");
        assert!(String::from_utf8(said).expect("utf8").contains("Opened the menu bar app's gate for Codex"));
    }

    #[test]
    fn clearing_the_gate_needs_a_terminal_and_the_tools_name_typed() {
        let ask = |terminal: bool, typed: &str| confirm_clear_gate(Agent::Codex, terminal, &mut std::io::Cursor::new(typed.to_string()));
        assert!(
            ask(false, "codex\n").expect_err("refused").to_string().contains("needs a terminal"),
            "no terminal, no matter what is piped in"
        );
        assert!(ask(true, "yes\n").expect_err("refused").to_string().contains("not confirmed"));
        assert!(ask(true, "").expect_err("refused").to_string().contains("not confirmed"));
        assert!(ask(true, "claude\n").is_err(), "another tool's name is not it");
        assert!(ask(true, " codex \n").is_ok());
    }
}

#[cfg(test)]
mod start_order_tests {
    /// The resets of claimed alerts and greetings must be awaited before the scheduler is spawned, or its first pass can
    /// hold a row they flip back: the order in `serve` is what keeps them apart.
    #[test]
    fn claims_are_put_back_before_the_scheduler_starts() {
        let src = include_str!("main.rs");
        let prepare = src.find("engine.prepare_alerts().await;").expect("serve prepares the alerts");
        let spawn = src.find("engine.spawn_scheduler();").expect("serve starts the scheduler");
        assert!(prepare < spawn, "prepare_alerts is awaited before spawn_scheduler");
        assert!(
            !src.contains(&format!("{}.{}", "resumer", "resume_alerts()")),
            "the spawned task must not reset claims after the scheduler started"
        );
    }
}
