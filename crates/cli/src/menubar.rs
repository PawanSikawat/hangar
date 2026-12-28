//! `hangar app install | remove | status` (#91): the macOS menu bar app, built on this Mac from the Swift sources
//! embedded in this binary (`crates/cli/menubar/`), so no one has to download or trust a prebuilt app.
//!
//! Nothing here runs unasked: `install.sh` never installs the app, it only rebuilds an installed one (`--if-installed`).
//! Every outside command goes through [`Host`], so the steps and the commands they build are tested on any system; the
//! macOS-only test builds the real app.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// The bundle id the app has, and the one an existing bundle must have before it is replaced or removed.
pub const BUNDLE_ID: &str = "io.github.pawansikawat.hangar";
/// The app's folder name.
pub const APP_NAME: &str = "Hangar.app";
/// The oldest macOS that has `SMAppService` (start at login).
pub const MIN_MACOS: &str = "13.0";

/// The Swift sources, in the order they are compiled.
pub const SOURCES: &[(&str, &str)] = &[
    ("main.swift", include_str!("../menubar/main.swift")),
    ("Client.swift", include_str!("../menubar/Client.swift")),
    ("StatusMenu.swift", include_str!("../menubar/StatusMenu.swift")),
    ("Hotkey.swift", include_str!("../menubar/Hotkey.swift")),
    ("CaptureBox.swift", include_str!("../menubar/CaptureBox.swift")),
];
const PLIST: &str = include_str!("../menubar/Info.plist.in");

/// What a command run through [`Host`] said.
pub struct Ran {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// The outside world: whether this is macOS, and running a program.
pub trait Host {
    fn macos(&self) -> bool;
    fn run(&self, program: &str, args: &[String]) -> std::io::Result<Ran>;
    /// Wait a little (polling for an app to quit); tests do not.
    fn pause(&self, ms: u64);
}

/// The real thing.
pub struct System;

impl Host for System {
    fn macos(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn pause(&self, ms: u64) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }

    fn run(&self, program: &str, args: &[String]) -> std::io::Result<Ran> {
        let out = std::process::Command::new(program).args(args).stdin(std::process::Stdio::null()).output()?;
        Ok(Ran {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

/// What to install and where.
pub struct Options {
    pub home: PathBuf,
    /// The Hangar program the app runs: this one.
    pub binary: PathBuf,
    pub version: String,
    /// The folder the app goes into (`~/Applications`).
    pub into: PathBuf,
    pub app_name: String,
    /// Build the bundle here and stop: no replacing, no quitting, no starting (CI, and a look at the result).
    pub out: Option<PathBuf>,
    /// Only when the app is already there (an upgrade by `install.sh`).
    pub if_installed: bool,
    pub arch: String,
}

impl Options {
    /// The options for a command: the install folder is `into`, else `user_home/Applications`; `exe` is the Hangar program
    /// the app will run (already resolved).
    #[allow(clippy::too_many_arguments)] // one value each, from the command line and the environment
    pub fn build(
        home: &Path,
        user_home: Option<PathBuf>,
        exe: PathBuf,
        into: Option<PathBuf>,
        out: Option<PathBuf>,
        app_name: String,
        if_installed: bool,
        absolute: impl Fn(PathBuf) -> PathBuf,
    ) -> Result<Options> {
        let into = match into {
            Some(i) => absolute(i),
            None => user_home.context("HOME is not set")?.join("Applications"),
        };
        Ok(Options {
            home: home.to_path_buf(),
            binary: exe,
            version: env!("CARGO_PKG_VERSION").to_string(),
            into,
            app_name,
            out: out.map(absolute),
            if_installed,
            arch: std::env::consts::ARCH.to_string(),
        })
    }

    pub fn target(&self) -> PathBuf {
        self.into.join(&self.app_name)
    }
}

/// The compiler's target for this machine: `arm64-apple-macos13.0`.
pub fn target_triple(arch: &str) -> String {
    let arch = if arch == "aarch64" { "arm64" } else { arch };
    format!("{arch}-apple-macos{MIN_MACOS}")
}

/// `xcrun swiftc` arguments (after `xcrun`) compiling `sources` into `exe`.
pub fn swiftc_args(arch: &str, sources: &[PathBuf], exe: &Path) -> Vec<String> {
    let mut a: Vec<String> = ["swiftc", "-O", "-target"].iter().map(ToString::to_string).collect();
    a.push(target_triple(arch));
    for f in ["AppKit", "Carbon", "ServiceManagement"] {
        a.extend(["-framework".to_string(), f.to_string()]);
    }
    a.extend(sources.iter().map(|s| s.display().to_string()));
    a.extend(["-o".to_string(), exe.display().to_string()]);
    a
}

/// `codesign` arguments: ad hoc (no paid account needed) with the hardened runtime, which blocks a debugger attaching or
/// code being injected into the running app.
pub fn codesign_args(bundle: &Path) -> Vec<String> {
    ["--force", "--sign", "-", "--options", "runtime", "--identifier", BUNDLE_ID]
        .iter()
        .map(ToString::to_string)
        .chain([bundle.display().to_string()])
        .collect()
}

pub fn verify_args(bundle: &Path) -> Vec<String> {
    ["--verify", "--strict"].iter().map(ToString::to_string).chain([bundle.display().to_string()]).collect()
}

fn xml(s: &str) -> String {
    // `@` too, so one value can never read as the next placeholder.
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('@', "&#64;")
}

/// `Info.plist`: the app's version, the program it runs and the home it talks to.
pub fn info_plist(version: &str, binary: &Path, home: &Path) -> String {
    PLIST
        .replace("@BUNDLE_ID@", BUNDLE_ID)
        .replace("@VERSION@", &xml(version))
        .replace("@BINARY@", &xml(&binary.display().to_string()))
        .replace("@HOME@", &xml(&home.display().to_string()))
}

/// The pid and bundle path in `lsappinfo info -only pid -only bundlepath -app <id>` output (`"pid"=80642`, then
/// `"LSBundlePath"="/Users/x/Applications/Hangar.app"`).
pub fn parse_lsappinfo(out: &str) -> Option<(i32, PathBuf)> {
    // `lsappinfo` names the path `"LSBundlePath"` (checked 2026-12-28).
    let field = |name: &str| {
        let line = out.lines().find(|l| l.trim_start().to_ascii_lowercase().starts_with(&format!("\"{name}\"")))?;
        Some(line.split_once('=')?.1.trim().trim_matches('"').to_string())
    };
    let pid = field("pid")?.parse::<i32>().ok().filter(|p| *p > 1)?;
    Some((pid, PathBuf::from(field("lsbundlepath").or_else(|| field("bundlepath"))?)))
}

/// What an install did, for the command to say.
#[derive(Debug)]
pub struct Report {
    pub bundle: PathBuf,
    pub replaced: bool,
    pub started: bool,
}

fn tool(host: &dyn Host, program: &str, args: &[String], what: &str) -> Result<Ran> {
    let r = host.run(program, args).with_context(|| format!("cannot run `{program}` to {what}"))?;
    if !r.ok {
        bail!("could not {what}: {}", r.stderr.trim().lines().last().unwrap_or("it failed without saying why"));
    }
    Ok(r)
}

/// The bundle id of the app at `bundle`, or `None` when it is not there or says none.
fn bundle_id(host: &dyn Host, bundle: &Path) -> Option<String> {
    let plist = bundle.join("Contents/Info.plist");
    if !plist.exists() {
        return None;
    }
    plist_value(host, &plist, "CFBundleIdentifier")
}

/// One string of an `Info.plist` (`plutil -extract`, which also reads plists that hold dates or data).
fn plist_value(host: &dyn Host, plist: &Path, key: &str) -> Option<String> {
    let args: Vec<String> =
        ["-extract", key, "raw", "-o", "-"].map(String::from).into_iter().chain([plist.display().to_string()]).collect();
    host.run("plutil", &args).ok().filter(|r| r.ok).map(|r| r.stdout.trim().to_string()).filter(|v| !v.is_empty())
}

/// The pid of the app running from `bundle`, by `lsappinfo` (only when its bundle path is this one: another copy of the app,
/// or an app of the same id elsewhere, is not it).
fn running_pid(host: &dyn Host, bundle: &Path) -> Option<i32> {
    let args = ["info", "-only", "pid", "-only", "bundlepath", "-app", BUNDLE_ID].map(String::from);
    let (pid, path) = host.run("lsappinfo", &args).ok().filter(|r| r.ok).and_then(|r| parse_lsappinfo(&r.stdout))?;
    // Both must exist and be the same folder: "neither exists" is no match.
    match (path.canonicalize(), bundle.canonicalize()) {
        (Ok(a), Ok(b)) if a == b => Some(pid),
        _ => None,
    }
}

/// Quit the app at `bundle` if it is running (SIGTERM), then wait, polling for about three seconds, until it is gone, so a
/// later `open` starts the new app instead of finding the dying one. Says whether one was asked to quit.
fn quit_running(host: &dyn Host, bundle: &Path) -> bool {
    let Some(pid) = running_pid(host, bundle) else { return false };
    if !host.run("kill", &["-TERM".to_string(), pid.to_string()]).is_ok_and(|r| r.ok) {
        return false;
    }
    for _ in 0..30 {
        if running_pid(host, bundle) != Some(pid) {
            break;
        }
        host.pause(100);
    }
    true
}

fn private_dir(p: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(p).with_context(|| format!("cannot make {}", p.display()))
}

/// Compile, bundle and sign the app in `work`, and return the bundle's path.
fn build(host: &dyn Host, o: &Options, work: &Path) -> Result<PathBuf> {
    let src = if o.out.is_some() {
        // A folder the caller gave is never removed or re-moded: the sources go in a folder of ours inside it.
        std::fs::create_dir_all(work).with_context(|| format!("cannot make {}", work.display()))?;
        let src = work.join("hangar-menubar-src");
        private_dir(&src)?;
        src
    } else {
        // A fresh private folder each time: nothing of an earlier build is kept or reused.
        let _ = std::fs::remove_dir_all(work);
        private_dir(work)?;
        work.to_path_buf()
    };
    let mut files = Vec::new();
    for (name, text) in SOURCES {
        let p = src.join(name);
        std::fs::write(&p, text).with_context(|| format!("cannot write {}", p.display()))?;
        files.push(p);
    }
    let bundle = work.join(APP_NAME);
    let macos = bundle.join("Contents/MacOS");
    std::fs::create_dir_all(&macos).with_context(|| format!("cannot make {}", macos.display()))?;
    let exe = macos.join("Hangar");
    tool(host, "xcrun", &swiftc_args(&o.arch, &files, &exe), "compile the menu bar app")?;
    let plist = bundle.join("Contents/Info.plist");
    std::fs::write(&plist, info_plist(&o.version, &o.binary, &o.home)).with_context(|| format!("cannot write {}", plist.display()))?;
    tool(host, "plutil", &["-lint".into(), plist.display().to_string()], "check the app's Info.plist")?;
    tool(host, "codesign", &codesign_args(&bundle), "sign the menu bar app")?;
    tool(host, "codesign", &verify_args(&bundle), "verify the menu bar app's signature")?;
    Ok(bundle)
}

/// Copy `built` to `stage`, quit the running app, and put the stage in `target`'s place: the old bundle is renamed aside
/// (and deleted last), put back if the new one cannot be moved in, and checked again at the last moment to be Hangar's, since
/// the long compile before this left time for something else to be put there. Says whether an app was replaced.
fn swap_in(host: &dyn Host, o: &Options, built: &Path, stage: &Path, target: &Path, quit: &mut bool) -> Result<bool> {
    tool(host, "ditto", &[built.display().to_string(), stage.display().to_string()], "copy the menu bar app into place")?;
    *quit = quit_running(host, target);
    let replaced = target.exists();
    if replaced {
        ours(host, target)?;
    }
    let aside = o.into.join(format!(".{}.old.{}", o.app_name, std::process::id()));
    let _ = std::fs::remove_dir_all(&aside);
    if replaced {
        std::fs::rename(target, &aside).with_context(|| format!("cannot move {} aside", target.display()))?;
    }
    if let Err(e) = std::fs::rename(stage, target) {
        if replaced && let Err(back) = std::fs::rename(&aside, target) {
            return Err(restore_failed(&e, &back, target, &aside));
        }
        return Err(anyhow::Error::new(e).context(format!("cannot move the new app to {}", target.display())));
    }
    if replaced && let Err(e) = std::fs::remove_dir_all(&aside) {
        eprintln!("{}", undeleted_note(&aside, &e));
    }
    Ok(replaced)
}

/// What is said about a set-aside copy an earlier install left.
fn leftover_note(path: &Path) -> String {
    format!("note: an earlier install left {}; delete it once the app works", path.display())
}

/// What an earlier install left beside the target when it stopped half way: a staged copy (`.<name>.new.<pid>`) that says it
/// is Hangar's is removed; a set-aside one (`.<name>.old.<pid>`) is named and left, as it may be the only copy.
fn sweep_leftovers(host: &dyn Host, o: &Options) {
    let Ok(entries) = std::fs::read_dir(&o.into) else { return };
    let prefix = format!(".{}", o.app_name);
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(&prefix) else { continue };
        if bundle_id(host, &e.path()).as_deref() != Some(BUNDLE_ID) && !rest.starts_with(".old.") {
            continue;
        }
        if rest.starts_with(".new.") {
            // A stage of an earlier install (the install lock means none is running now).
            let _ = std::fs::remove_dir_all(e.path());
        } else if rest.starts_with(".old.") {
            // A set-aside copy may be the only one left after a failed restore: never deleted here.
            eprintln!("{}", leftover_note(&e.path()));
        }
    }
}

/// The error when the new app could not be moved in and the old one could not be put back: says where the old one is.
fn restore_failed(e: &std::io::Error, back: &std::io::Error, target: &Path, aside: &Path) -> anyhow::Error {
    anyhow::anyhow!(
        "cannot move the new app to {} ({e}), and the old one could not be put back ({back}): it is at {}",
        target.display(),
        aside.display()
    )
}

/// What is said when the old app, replaced, could not be deleted.
fn undeleted_note(aside: &Path, e: &std::io::Error) -> String {
    format!("note: could not delete the old app at {} ({e}); it is safe to delete by hand", aside.display())
}

/// `hangar app install` as the command runs it: an upgrade keeps the home the app was built for unless one was named, and
/// what happened is written to `out`.
pub fn run_install(host: &dyn Host, mut o: Options, home_given: bool, out: &mut dyn std::io::Write) -> Result<()> {
    if o.if_installed
        && !home_given
        && let Some(h) = installed_home(host, &o)?
    {
        o.home = h;
    }
    let report = install(host, &o)?;
    if let Some(line) = install_report(report.as_ref(), o.out.is_some()) {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// `hangar app status` as the command runs it.
pub fn run_status(host: &dyn Host, o: &Options, out: &mut dyn std::io::Write) -> Result<()> {
    for line in status_report(&status(host, o), &o.target()) {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

/// `Ok` only when the folder at `target` says it is Hangar's app.
fn ours(host: &dyn Host, target: &Path) -> Result<()> {
    match bundle_id(host, target) {
        Some(id) if id == BUNDLE_ID => Ok(()),
        other => bail!(
            "{} is another app (bundle id {}), not Hangar's: move it away or remove it first, nothing was changed",
            target.display(),
            other.unwrap_or_else(|| "none".into())
        ),
    }
}

/// One install or remove at a time per home: an exclusive lock on a file in the home's `state/`, held until the guard drops.
pub struct InstallLock(#[allow(dead_code)] std::fs::File);

pub fn lock_install(home: &Path) -> Result<InstallLock> {
    let dir = home.join("state");
    private_dir(&dir)?;
    let path = dir.join("app-install.lock");
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    f.lock().with_context(|| format!("cannot lock {}", path.display()))?;
    Ok(InstallLock(f))
}

/// `hangar app install`. Returns `None` for `--if-installed` when the app is not there.
pub fn install(host: &dyn Host, o: &Options) -> Result<Option<Report>> {
    if !host.macos() {
        bail!("the menu bar app is for macOS only");
    }
    check_app_name(&o.app_name)?;
    // A folder given to `--out` is never emptied: only a new or empty one is built in.
    if let Some(out) = &o.out
        && std::fs::read_dir(out).is_ok_and(|mut d| d.next().is_some())
    {
        bail!("{} is not empty: give --out a new or empty folder (it is never cleared)", out.display());
    }
    let target = o.target();
    if o.if_installed && o.out.is_none() && !target.exists() {
        return Ok(None);
    }
    if !host.run("xcrun", &["--find".into(), "swiftc".into()]).is_ok_and(|r| r.ok) {
        bail!(
            "Apple's Command Line Tools are needed to build the menu bar app: run `xcode-select --install`, then `hangar app install` again"
        );
    }
    if o.out.is_none() && target.exists() {
        // Only ever replaced when it says it is Hangar's: a folder whose id cannot be read is not.
        match bundle_id(host, &target) {
            Some(id) if id == BUNDLE_ID => {}
            other => bail!(
                "{} is another app (bundle id {}), not Hangar's: move it away or remove it first, nothing was changed",
                target.display(),
                other.unwrap_or_else(|| "none".into())
            ),
        }
    }
    let _lock = o.out.is_none().then(|| lock_install(&o.home)).transpose()?;
    let work = o.out.clone().unwrap_or_else(|| o.home.join("state/app-build"));
    let built = build(host, o, &work)?;
    if o.out.is_some() {
        return Ok(Some(Report { bundle: built, replaced: false, started: false }));
    }
    // Staged beside the target (same disk), so the swap is renames. Whatever goes wrong, the stage goes and the old app stays.
    std::fs::create_dir_all(&o.into).with_context(|| format!("cannot make {}", o.into.display()))?;
    let stage = o.into.join(format!(".{}.new.{}", o.app_name, std::process::id()));
    let _ = std::fs::remove_dir_all(&stage);
    sweep_leftovers(host, o);
    let mut quit = false;
    let swapped = swap_in(host, o, &built, &stage, &target, &mut quit);
    if swapped.is_err() {
        let _ = std::fs::remove_dir_all(&stage);
        // The old app was quit for the swap and stays: start it again.
        if quit && target.exists() && bundle_id(host, &target).as_deref() == Some(BUNDLE_ID) {
            host.run("open", &["-g".into(), target.display().to_string()]).ok();
        }
    }
    let replaced = swapped?;
    let started = host.run("open", &["-g".into(), target.display().to_string()]).is_ok_and(|r| r.ok);
    let _ = std::fs::remove_dir_all(&work);
    Ok(Some(Report { bundle: target, replaced, started }))
}

/// The app's folder name: one plain name ending in `.app`, so it cannot be empty, climb out of the install folder or
/// make the install folder itself the thing replaced.
pub fn check_app_name(name: &str) -> Result<()> {
    let plain =
        Path::new(name).components().count() == 1 && Path::new(name).components().all(|c| matches!(c, std::path::Component::Normal(_)));
    if !(plain && name.len() > ".app".len() && name.ends_with(".app")) {
        bail!("`{name}` is not an app name: use one plain folder name ending in .app");
    }
    Ok(())
}

/// `hangar app remove`: quit it, delete the bundle (only one that is Hangar's) and end its session. Says whether a bundle was
/// there.
pub fn remove(host: &dyn Host, o: &Options) -> Result<bool> {
    check_app_name(&o.app_name)?;
    let _lock = o.home.exists().then(|| lock_install(&o.home)).transpose()?;
    let target = o.target();
    let existed = target.exists();
    // What goes wrong with the folder is said after the session has ended: the session is the app's, whatever its folder.
    let problem: Option<String> = if existed {
        (|| -> Result<Option<String>> {
            match bundle_id(host, &target) {
                Some(id) if id == BUNDLE_ID => {}
                other => bail!(
                    "{} is not Hangar's app (bundle id {}), so it was left alone",
                    target.display(),
                    other.unwrap_or_else(|| "none".into())
                ),
            }
            quit_running(host, &target);
            // Again, right before it goes: quitting took a moment.
            ours(host, &target).map_err(|_| anyhow::anyhow!("{} changed while the app quit, so it was left alone", target.display()))?;
            // Renamed first, so a delete that stops half way never leaves a bundle that is part of one.
            let aside = o.into.join(format!(".{}.old.{}", o.app_name, std::process::id()));
            let _ = std::fs::remove_dir_all(&aside);
            std::fs::rename(&target, &aside).with_context(|| format!("cannot move {} aside to remove it", target.display()))?;
            Ok(std::fs::remove_dir_all(&aside)
                .err()
                .map(|e| format!("the app is removed, but {} could not be deleted ({e}): delete it by hand", aside.display())))
        })()
        .unwrap_or_else(|e| Some(format!("{e:#}")))
    } else {
        None
    };
    hangar_engine::authority::disconnect_app(&o.home).with_context(|| format!("cannot end the app's session in {}", o.home.display()))?;
    if let Some(why) = problem {
        bail!("{why}");
    }
    Ok(existed)
}

/// The home the installed app was built for (its plist's `HangarHome`), so an upgrade keeps pointing at it.
pub fn installed_home(host: &dyn Host, o: &Options) -> Result<Option<PathBuf>> {
    let target = o.target();
    if !target.exists() {
        return Ok(None);
    }
    let plist = target.join("Contents/Info.plist");
    match plist_value(host, &plist, "CFBundleIdentifier") {
        Some(id) if id == BUNDLE_ID => {}
        Some(_) => return Ok(None), // another app's: install will say so
        None => bail!("cannot read {}: say which home to keep with --home, or run `hangar app remove` first", plist.display()),
    }
    match plist_value(host, &plist, "HangarHome").map(PathBuf::from).filter(|h| h.is_absolute()) {
        Some(h) => Ok(Some(h)),
        None => bail!("the installed app does not say which home it was built for: pass --home"),
    }
}

/// What `hangar app install` says it did: nothing (an upgrade with no app), a scratch build, or an install.
pub fn install_report(report: Option<&Report>, built_only: bool) -> Option<String> {
    let r = report?;
    Some(if built_only {
        format!("Built {} (not installed).", r.bundle.display())
    } else {
        format!(
            "{} {}.{}",
            if r.replaced { "Updated" } else { "Installed" },
            r.bundle.display(),
            if r.started { " It is in the menu bar now." } else { " Open it from there to start it." }
        )
    })
}

/// What `hangar app remove` says.
pub fn remove_report(removed: bool, target: &Path) -> String {
    if removed {
        format!(
            "Removed {}. Turn off Start Hangar at login in the app's menu before removing it: macOS may keep listing the login item (in System Settings, Login Items) after the app is gone.",
            target.display()
        )
    } else {
        "The menu bar app is not installed.".to_string()
    }
}

/// The lines `hangar app status` prints.
pub fn status_report(s: &Status, target: &Path) -> Vec<String> {
    if let Some(other) = &s.other_app {
        return vec![format!("{} is another app (bundle id {other}), not Hangar's.", target.display())];
    }
    if !s.installed {
        return vec!["The menu bar app is not installed. Install it with `hangar app install`.".to_string()];
    }
    let v = s.version.clone().unwrap_or_default();
    let mut out = vec![format!(
        "Installed: {} (version {v}{})",
        target.display(),
        if v == env!("CARGO_PKG_VERSION") { "" } else { ", not this Hangar's: run `hangar app install`" }
    )];
    if let Some(b) = &s.binary {
        out.push(format!("Runs: {b}"));
    }
    out.push(match s.last_used {
        Some(t) => format!("Last talked to Hangar: {}", t.format("%Y-%m-%d %H:%M UTC")),
        None => "Has not connected to this Hangar yet.".to_string(),
    });
    out
}

/// What `hangar app status` knows.
pub struct Status {
    pub installed: bool,
    pub version: Option<String>,
    pub binary: Option<String>,
    pub other_app: Option<String>,
    pub last_used: Option<chrono::DateTime<chrono::Utc>>,
}

/// Read the installed app's `Info.plist` and the app's session.
pub fn status(host: &dyn Host, o: &Options) -> Status {
    let plist = o.target().join("Contents/Info.plist");
    let id = plist_value(host, &plist, "CFBundleIdentifier");
    let text = |k: &str| plist_value(host, &plist, k);
    Status {
        installed: id.as_deref() == Some(BUNDLE_ID),
        version: text("CFBundleShortVersionString"),
        binary: text("HangarBinary"),
        other_app: id.filter(|i| i != BUNDLE_ID),
        last_used: hangar_engine::authority::app_session(&o.home).map(|s| s.last_used),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// A stand-in for the system: records every command, answers from a script, and makes the files the real tools make.
    struct Fake {
        macos: bool,
        swiftc: bool,
        /// What `plutil -convert json` says of an installed app.
        installed: RefCell<Option<String>>,
        /// What `lsappinfo` says about a running app.
        running: RefCell<Option<String>>,
        /// Whether the app is gone once it was sent SIGTERM (else it lingers).
        dies: bool,
        fail: Option<&'static str>,
        log: RefCell<Vec<String>>,
    }

    impl Fake {
        fn new() -> Self {
            Fake {
                macos: true,
                swiftc: true,
                installed: RefCell::new(None),
                running: RefCell::new(None),
                dies: true,
                fail: None,
                log: RefCell::new(vec![]),
            }
        }
        fn ran(&self, needle: &str) -> bool {
            self.log.borrow().iter().any(|l| l.contains(needle))
        }
    }

    impl Host for Fake {
        fn macos(&self) -> bool {
            self.macos
        }

        fn pause(&self, _ms: u64) {
            self.log.borrow_mut().push("pause".into());
        }

        fn run(&self, program: &str, args: &[String]) -> std::io::Result<Ran> {
            self.log.borrow_mut().push(format!("{program} {}", args.join(" ")));
            let done = |ok: bool, out: &str| {
                Ok(Ran { ok, stdout: out.into(), stderr: if ok { String::new() } else { "no good\nreally no good".into() } })
            };
            if self.fail == Some(program) {
                return done(false, "");
            }
            match (program, args.first().map(String::as_str)) {
                ("xcrun", Some("--find")) => done(self.swiftc, ""),
                ("xcrun", _) => {
                    let exe = args.last().expect("-o target");
                    std::fs::write(exe, "exe").expect("the compiler's output");
                    done(true, "")
                }
                ("plutil", Some("-extract")) => {
                    let value = self.installed.borrow().as_ref().and_then(|json| {
                        let v: serde_json::Value = serde_json::from_str(json).ok()?;
                        v[args[1].as_str()].as_str().map(String::from)
                    });
                    match value {
                        Some(v) => done(true, &format!("{v}\n")),
                        None => done(false, ""),
                    }
                }
                ("ditto", _) => {
                    let to = Path::new(&args[1]);
                    std::fs::create_dir_all(to.join("Contents")).expect("copy");
                    std::fs::copy(Path::new(&args[0]).join("Contents/Info.plist"), to.join("Contents/Info.plist")).expect("copy plist");
                    done(true, "")
                }
                ("lsappinfo", _) => match &*self.running.borrow() {
                    Some(out) => done(true, out),
                    None => done(false, ""),
                },
                ("kill", _) => {
                    if self.dies {
                        *self.running.borrow_mut() = None;
                    }
                    done(true, "")
                }
                _ => done(true, ""),
            }
        }
    }

    fn opts(root: &Path) -> Options {
        Options {
            home: root.join("home"),
            binary: PathBuf::from("/opt/it's & <mine>/hangar"),
            version: "1.2.3".into(),
            into: root.join("Applications"),
            app_name: APP_NAME.into(),
            out: None,
            if_installed: false,
            arch: "aarch64".into(),
        }
    }

    fn ids(json: &str) -> String {
        format!(r#"{{"CFBundleIdentifier":"{json}"}}"#)
    }

    #[test]
    fn the_commands_are_built_for_this_arch_with_the_frameworks_and_an_ad_hoc_hardened_signature() {
        assert_eq!(target_triple("aarch64"), "arm64-apple-macos13.0");
        assert_eq!(target_triple("x86_64"), "x86_64-apple-macos13.0");
        let a = swiftc_args(
            "aarch64",
            &[PathBuf::from("/b/main.swift"), PathBuf::from("/b/Hotkey.swift")],
            Path::new("/b/Hangar.app/Contents/MacOS/Hangar"),
        );
        let line = a.join(" ");
        assert!(line.starts_with("swiftc -O -target arm64-apple-macos13.0 -framework AppKit -framework Carbon -framework ServiceManagement /b/main.swift /b/Hotkey.swift"), "{line}");
        assert!(line.ends_with("-o /b/Hangar.app/Contents/MacOS/Hangar"), "{line}");
        assert_eq!(
            codesign_args(Path::new("/b/Hangar.app")).join(" "),
            "--force --sign - --options runtime --identifier io.github.pawansikawat.hangar /b/Hangar.app"
        );
        assert_eq!(verify_args(Path::new("/b/Hangar.app")).join(" "), "--verify --strict /b/Hangar.app");
        assert_eq!(
            parse_lsappinfo("\"pid\"=4242\n\"LSBundlePath\"=\"/Users/x/Applications/Hangar.app\"\n"),
            Some((4242, PathBuf::from("/Users/x/Applications/Hangar.app")))
        );
        assert_eq!(parse_lsappinfo("\"pid\" = 1\n\"bundlepath\"=\"/x\""), None, "pid 1 is never ours");
        assert_eq!(parse_lsappinfo("\"pid\"=abc\n\"bundlepath\"=\"/x\""), None);
        assert_eq!(parse_lsappinfo("\"pid\"=7"), None);
        assert_eq!(parse_lsappinfo(""), None);
    }

    #[test]
    fn the_plist_names_the_version_the_program_and_the_home_escaped_and_nothing_that_listens() {
        let p = info_plist("1.2.3", Path::new("/opt/it's & <mine>/hangar"), Path::new("/Users/a \"b\"/Hangar"));
        assert!(p.contains("<key>HangarBinary</key>\n\t<string>/opt/it's &amp; &lt;mine&gt;/hangar</string>"), "{p}");
        assert!(p.contains("<string>/Users/a &quot;b&quot;/Hangar</string>") && p.contains("<string>1.2.3</string>"), "{p}");
        assert!(p.contains("<string>io.github.pawansikawat.hangar</string>") && p.contains("<key>LSUIElement</key>\n\t<true/>"));
        assert!(p.contains("<string>13.0</string>") && !p.contains('@'), "every placeholder is filled: {p}");
        // Nothing in the template lets another program talk to the app: no URL types, services, document types, scripting.
        for key in [
            "CFBundleURLTypes",
            "NSServices",
            "CFBundleDocumentTypes",
            "NSAppleScriptEnabled",
            "OSAScriptingDefinition",
            "NSUserActivityTypes",
            "UTExportedTypeDeclarations",
            "NSSupportsAutomaticTermination",
            "XPCService",
            "NSExtension",
            "LSBackgroundOnly",
        ] {
            assert!(!PLIST.contains(key), "{key}");
        }
    }

    /// The app listens on nothing, writes nothing, runs only the program it was built for and takes no input from outside:
    /// a scan of its sources for the APIs that would change that.
    #[test]
    fn the_swift_sources_use_no_listener_ipc_scripting_file_write_or_launch_argument_api() {
        let forbidden = [
            // Listening, or being reached by another process.
            "NWListener",
            "NSXPC",
            "xpc_",
            "CFMessagePort",
            "NSMachPort",
            "NSSocketPort",
            "CFSocket",
            "bootstrap_",
            "NSConnection",
            "DistributedNotificationCenter",
            "CFNotificationCenterGetDistributedCenter",
            "NSAppleScript",
            "OSAScript",
            "NSAppleEventManager",
            "NSServicesProvider",
            "servicesProvider",
            "registerServicesMenu",
            "NSPasteboard",
            "NSUserActivity",
            "handleOpen",
            "application(_ application: NSApplication, open",
            "application(_ sender: NSApplication, openFile",
            "NSWorkspace.shared.open",
            "listen(",
            "bind(",
            "accept(",
            "GCDAsyncSocket",
            "SocketPort",
            // Writing files.
            "FileManager",
            "createFile",
            ".write(to",
            ".write(toFile",
            "FileHandle(forWriting",
            "forWritingAtPath",
            "forUpdating",
            "UserDefaults",
            "NSKeyedArchiver",
            "fopen(",
            "open(\"",
            // What the app is started with.
            "CommandLine",
            "ProcessInfo.processInfo.arguments",
            "launchArguments",
            // A shell string built from text typed by the owner, or a network that is not loopback.
            "NSTask",
            "system(",
            "popen(",
            "dlopen",
            "NSAppleScript",
            "https://",
            "WKWebView",
            "WebKit",
        ];
        for (name, text) in SOURCES {
            let code: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n");
            for api in forbidden {
                assert!(!code.contains(api), "{name} uses {api}");
            }
        }
        // The only program started is the one named in the plist or the user's login shell (to start Hangar), and the only
        // address talked to is the loopback address Hangar named.
        let all: String = SOURCES.iter().map(|(_, t)| *t).collect();
        assert_eq!(all.matches("Process()").count(), 3, "each start of a program is deliberate: connect, open a page, start Hangar");
        assert_eq!(all.matches("http://").count(), 1);
        assert!(all.contains("\"http://\\(listen)\\(path)\""), "only the listen address Hangar printed");
        assert!(
            all.contains("st.st_uid != getuid() && st.st_uid != 0")
                && all.contains("(st.st_mode & 0o022) != 0")
                && all.contains("(dir.st_mode & 0o002) != 0"),
            "the program is the user's or root's, nobody else can write it, and its real folder is not writable by everyone"
        );
    }

    #[test]
    fn an_install_compiles_signs_checks_swaps_in_and_starts_the_app_and_leaves_nothing_staged() {
        let t = tempfile::tempdir().expect("tempdir");
        let o = opts(t.path());
        let fake = Fake::new();
        let r = install(&fake, &o).expect("installs").expect("a report");
        assert_eq!((r.replaced, r.started), (false, true));
        assert_eq!(r.bundle, t.path().join("Applications/Hangar.app"));
        let plist = std::fs::read_to_string(r.bundle.join("Contents/Info.plist")).expect("plist");
        assert!(plist.contains("&lt;mine&gt;"), "{plist}");
        let log = fake.log.borrow().join("\n");
        let order: Vec<usize> =
            ["xcrun --find swiftc", "xcrun swiftc", "plutil -lint", "codesign --force", "codesign --verify --strict", "ditto", "open -g"]
                .iter()
                .map(|n| log.find(n).unwrap_or_else(|| panic!("`{n}` was not run: {log}")))
                .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "in order: {log}");
        let left: Vec<String> = std::fs::read_dir(t.path().join("Applications"))
            .expect("dir")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["Hangar.app"], "no staged copy is left");
        assert!(!o.home.join("state/app-build").exists(), "the build folder goes");
        // The build folder is private, and a fresh one each time.
        // Updating: the same again over an installed app of ours, quitting the one that runs.
        *fake.installed.borrow_mut() = Some(ids(BUNDLE_ID));
        let running = Fake::new();
        std::fs::create_dir_all(r.bundle.join("Contents")).expect("bundle");
        *running.running.borrow_mut() = Some(format!("\"pid\"=4242\n\"LSBundlePath\"=\"{}\"\n", r.bundle.display()));
        *running.installed.borrow_mut() = Some(ids(BUNDLE_ID));
        let again = install(&running, &o).expect("updates").expect("report");
        assert!(again.replaced && running.ran("kill -TERM 4242"), "{:?}", running.log.borrow());
        // Another copy of the app, elsewhere, is not quit.
        let elsewhere = Fake::new();
        *elsewhere.running.borrow_mut() = Some("\"pid\"=77\n\"bundlepath\"=\"/Applications/Hangar.app\"\n".into());
        *elsewhere.installed.borrow_mut() = Some(ids(BUNDLE_ID));
        install(&elsewhere, &o).expect("updates");
        assert!(!elsewhere.ran("kill"), "{:?}", elsewhere.log.borrow());
    }

    #[test]
    fn an_install_refuses_what_it_cannot_do_and_changes_nothing_when_it_does() {
        let t = tempfile::tempdir().expect("tempdir");
        let o = opts(t.path());
        let mut f = Fake::new();
        f.macos = false;
        assert!(install(&f, &o).expect_err("not macOS").to_string().contains("macOS only"));
        assert!(remove(&f, &o).is_ok(), "removing needs no compiler and no macOS");
        let mut f = Fake::new();
        f.swiftc = false;
        let e = install(&f, &o).expect_err("no compiler").to_string();
        assert!(e.contains("Command Line Tools") && e.contains("xcode-select --install"), "{e}");
        assert!(!f.ran("xcrun swiftc"));
        // A folder that is another app is never replaced.
        std::fs::create_dir_all(o.target().join("Contents")).expect("mkdir");
        std::fs::write(o.target().join("Contents/Info.plist"), "x").expect("plist");
        let f = Fake::new();
        *f.installed.borrow_mut() = Some(ids("com.example.other"));
        let e = install(&f, &o).expect_err("other app").to_string();
        assert!(e.contains("com.example.other") && e.contains("nothing was changed"), "{e}");
        assert!(o.target().join("Contents/Info.plist").exists() && !f.ran("xcrun swiftc"));
        // Each step that can fail says which, and stops.
        for (tool, what) in [("xcrun", "compile"), ("plutil", "Info.plist"), ("codesign", "sign"), ("ditto", "copy")] {
            let t2 = tempfile::tempdir().expect("tempdir");
            let mut f = Fake::new();
            f.fail = Some(tool);
            let e = install(&f, &opts(t2.path())).err().map(|e| e.to_string());
            if tool == "xcrun" {
                assert!(e.as_deref().is_some_and(|e| e.contains("Command Line Tools")), "{e:?}: --find fails first");
            } else {
                assert!(e.as_deref().is_some_and(|e| e.contains(what) && e.contains("really no good")), "{tool}: {e:?}");
                assert!(!f.ran("open -g"), "{tool}");
            }
        }
    }

    #[test]
    fn an_app_name_is_one_plain_folder_name_and_an_out_folder_is_never_cleared() {
        for ok in ["Hangar.app", "Hangar test.app", "H.app"] {
            assert!(check_app_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", ".", "..", ".app", "../X.app", "a/b.app", "/abs.app", "Hangar", "Hangar.app/", "x.app/.."] {
            assert!(check_app_name(bad).is_err(), "`{bad}`");
        }
        let t = tempfile::tempdir().expect("tempdir");
        let mut o = opts(t.path());
        o.app_name = String::new();
        let f = Fake::new();
        assert!(install(&f, &o).is_err() && remove(&f, &o).is_err() && f.log.borrow().is_empty(), "nothing is run or deleted");
        assert!(o.into.parent().is_some_and(Path::exists));
        // A folder with anything in it is no place to build.
        let mut o = opts(t.path());
        let out = t.path().join("precious");
        std::fs::create_dir_all(&out).expect("mkdir");
        std::fs::write(out.join("mine.txt"), "x").expect("file");
        o.out = Some(out.clone());
        let e = install(&f, &o).expect_err("refused").to_string();
        assert!(e.contains("not empty") && out.join("mine.txt").exists() && f.log.borrow().is_empty(), "{e}");
        // An empty one is fine.
        std::fs::remove_file(out.join("mine.txt")).expect("rm");
        assert!(install(&f, &o).expect("builds").is_some());
        // A value holding another placeholder is only text.
        let p = info_plist("1", Path::new("/x/@HOME@/hangar"), Path::new("/h"));
        assert!(p.contains("/x/&#64;HOME&#64;/hangar") && p.contains("<string>/h</string>"), "{p}");
    }

    #[test]
    fn the_swap_waits_for_the_old_app_to_quit_keeps_it_on_failure_and_deletes_the_old_bundle_last() {
        let t = tempfile::tempdir().expect("tempdir");
        let o = opts(t.path());
        std::fs::create_dir_all(o.target().join("Contents")).expect("old");
        std::fs::write(o.target().join("Contents/Info.plist"), "old").expect("plist");
        std::fs::write(o.target().join("Contents/marker"), "old").expect("marker");
        let run = |f: &Fake| {
            *f.installed.borrow_mut() = Some(ids(BUNDLE_ID));
            *f.running.borrow_mut() = Some(format!("\"pid\"=4242\n\"LSBundlePath\"=\"{}\"\n", o.target().display()));
        };
        // It lingers for a while after SIGTERM: the new app is started only once it is gone (polled, never slept in tests).
        let f = Fake::new();
        run(&f);
        let mut f2 = Fake::new();
        f2.dies = false;
        run(&f2);
        let r = install(&f, &o).expect("installs").expect("report");
        assert!(r.replaced && !o.target().join("Contents/marker").exists(), "the new bundle is in place");
        let log = f.log.borrow().join("\n");
        assert!(log.find("kill -TERM 4242") < log.find("open -g"), "{log}");
        assert!(std::fs::read_dir(&o.into).expect("dir").flatten().all(|e| e.file_name() == "Hangar.app"), "no stage or old copy is left");
        // One that never quits: bounded polling, then it goes on.
        std::fs::create_dir_all(o.target().join("Contents")).expect("old");
        std::fs::write(o.target().join("Contents/Info.plist"), "old").expect("plist");
        run(&f2);
        install(&f2, &o).expect("installs anyway");
        assert_eq!(f2.log.borrow().iter().filter(|l| *l == "pause").count(), 30);
        // Something that is not Hangar's put there while the compile ran: refused at the swap, the stage removed.
        let f3 = Fake::new();
        *f3.installed.borrow_mut() = Some(ids(BUNDLE_ID));
        *f3.running.borrow_mut() = Some(format!("\"pid\"=4242\n\"LSBundlePath\"=\"{}\"\n", o.target().display()));
        struct Swapper<'a>(&'a Fake);
        impl Host for Swapper<'_> {
            fn macos(&self) -> bool {
                true
            }
            fn pause(&self, _: u64) {}
            fn run(&self, program: &str, args: &[String]) -> std::io::Result<Ran> {
                if program == "ditto" {
                    // The copy is made; now the id of what is at the target changes.
                    *self.0.installed.borrow_mut() = Some(ids("com.example.other"));
                }
                self.0.run(program, args)
            }
        }
        let e = install(&Swapper(&f3), &o).expect_err("refused").to_string();
        assert!(e.contains("com.example.other"), "{e}");
        assert!(!f3.ran("open -g"), "the old app was quit, but what is there now is not ours: nothing is started");
        assert!(o.target().join("Contents/Info.plist").exists(), "what was there stays");
        assert!(std::fs::read_dir(&o.into).expect("dir").flatten().all(|e| e.file_name() == "Hangar.app"), "the stage is gone");
        // A new app that cannot be moved in leaves the old one where it was.
        let mut o2 = opts(t.path());
        o2.app_name = "Gone.app".into();
        std::fs::create_dir_all(o2.target().join("Contents")).expect("old");
        std::fs::write(o2.target().join("Contents/Info.plist"), "old").expect("plist");
        struct NoStage<'a>(&'a Fake);
        impl Host for NoStage<'_> {
            fn macos(&self) -> bool {
                true
            }
            fn pause(&self, _: u64) {}
            fn run(&self, program: &str, args: &[String]) -> std::io::Result<Ran> {
                if program == "ditto" {
                    return Ok(Ran { ok: true, stdout: String::new(), stderr: String::new() }); // copies nothing: the rename fails
                }
                self.0.run(program, args)
            }
        }
        let f4 = Fake::new();
        *f4.installed.borrow_mut() = Some(ids(BUNDLE_ID));
        assert!(install(&NoStage(&f4), &o2).is_err());
        assert_eq!(std::fs::read_to_string(o2.target().join("Contents/Info.plist")).expect("old stays"), "old");
        // `remove` checks again after the app quit.
        let f5 = Fake::new();
        *f5.installed.borrow_mut() = Some(ids(BUNDLE_ID));
        assert!(remove(&f5, &o).expect("removed"));
    }

    #[test]
    fn remove_ends_the_session_whatever_is_at_the_folder_and_installs_take_turns() {
        let t = tempfile::tempdir().expect("tempdir");
        let o = opts(t.path());
        std::fs::create_dir_all(o.home.join("state")).expect("state");
        let token = hangar_engine::authority::connect_app(&o.home, "1").expect("session");
        std::fs::create_dir_all(o.target().join("Contents")).expect("app");
        std::fs::write(o.target().join("Contents/Info.plist"), "x").expect("plist");
        let f = Fake::new();
        *f.installed.borrow_mut() = Some(ids("com.example.other"));
        assert!(remove(&f, &o).is_err(), "another app is left alone and said");
        assert!(!hangar_engine::authority::app_check(&o.home, &token), "the session ended all the same");
        assert!(o.target().exists());
        // Installs and removes take turns: while one holds the lock, another cannot.
        let held = lock_install(&o.home).expect("lock");
        let other = std::fs::OpenOptions::new().write(true).open(o.home.join("state/app-install.lock")).expect("open");
        assert!(other.try_lock().is_err(), "a second one has to wait");
        drop(held);
        // Another test forking a program at this moment holds a copy of the descriptor until that program starts (it is closed
        // on exec), so the lock may stay taken for an instant after it was let go: allow that, up to a second.
        let mut got = other.try_lock().is_ok();
        for _ in 0..20 {
            if got {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            got = other.try_lock().is_ok();
        }
        assert!(got, "and may go once the first is done");
    }

    #[test]
    fn the_commands_words_and_options_are_built_without_a_mac() {
        let abs = |p: PathBuf| if p.is_absolute() { p } else { PathBuf::from("/cwd").join(p) };
        let o = Options::build(Path::new("/h"), Some("/Users/x".into()), "/bin/hangar".into(), None, None, "Hangar.app".into(), false, abs)
            .expect("options");
        assert_eq!(
            (o.into.as_path(), o.binary.as_path(), o.out.as_ref()),
            (Path::new("/Users/x/Applications"), Path::new("/bin/hangar"), None)
        );
        let o = Options::build(Path::new("/h"), None, "/b".into(), Some("apps".into()), Some("out".into()), "H.app".into(), true, abs)
            .expect("options");
        assert_eq!((o.into.as_path(), o.out.as_deref(), o.if_installed), (Path::new("/cwd/apps"), Some(Path::new("/cwd/out")), true));
        assert!(Options::build(Path::new("/h"), None, "/b".into(), None, None, "H.app".into(), false, abs).is_err(), "no HOME, no folder");

        let report = |replaced, started| Report { bundle: "/A/Hangar.app".into(), replaced, started };
        assert_eq!(install_report(None, false), None, "an upgrade with no app says nothing");
        assert_eq!(install_report(Some(&report(false, false)), true).as_deref(), Some("Built /A/Hangar.app (not installed)."));
        assert_eq!(
            install_report(Some(&report(false, true)), false).as_deref(),
            Some("Installed /A/Hangar.app. It is in the menu bar now.")
        );
        assert_eq!(
            install_report(Some(&report(true, false)), false).as_deref(),
            Some("Updated /A/Hangar.app. Open it from there to start it.")
        );
        assert!(remove_report(true, Path::new("/A/Hangar.app")).starts_with("Removed /A/Hangar.app."));
        assert_eq!(remove_report(false, Path::new("/A/Hangar.app")), "The menu bar app is not installed.");

        let target = Path::new("/A/Hangar.app");
        let none = Status { installed: false, version: None, binary: None, other_app: None, last_used: None };
        assert!(status_report(&none, target)[0].contains("not installed"));
        let other = Status { other_app: Some("com.example.other".into()), ..none_clone(&none) };
        assert!(status_report(&other, target)[0].contains("another app (bundle id com.example.other)"));
        let now = chrono::Utc::now();
        let ours = Status {
            installed: true,
            version: Some(env!("CARGO_PKG_VERSION").into()),
            binary: Some("/b/hangar".into()),
            other_app: None,
            last_used: Some(now),
        };
        let lines = status_report(&ours, target);
        assert_eq!(lines.len(), 3);
        assert!(
            lines[0].ends_with(&format!("(version {})", env!("CARGO_PKG_VERSION")))
                && lines[1] == "Runs: /b/hangar"
                && lines[2].starts_with("Last talked to Hangar: ")
        );
        let old = Status { version: Some("0.0.1".into()), binary: None, last_used: None, ..none_clone(&ours) };
        let lines = status_report(&old, target);
        assert!(
            lines[0].contains("not this Hangar's") && lines[1] == "Has not connected to this Hangar yet." && lines.len() == 2,
            "{lines:?}"
        );
    }

    fn none_clone(s: &Status) -> Status {
        Status {
            installed: s.installed,
            version: s.version.clone(),
            binary: s.binary.clone(),
            other_app: s.other_app.clone(),
            last_used: s.last_used,
        }
    }

    #[test]
    fn the_install_and_status_commands_write_what_they_did_and_the_real_host_runs_programs() {
        let t = tempfile::tempdir().expect("tempdir");
        let o = opts(t.path());
        // An upgrade keeps the home the installed app names, and says it updated.
        std::fs::create_dir_all(o.target().join("Contents")).expect("app");
        std::fs::write(o.target().join("Contents/Info.plist"), "x").expect("plist");
        let f = Fake::new();
        *f.installed.borrow_mut() =
            Some(format!(r#"{{"CFBundleIdentifier":"{BUNDLE_ID}","HangarHome":"{}"}}"#, t.path().join("kept").display()));
        let mut o2 = opts(t.path());
        o2.if_installed = true;
        let mut said = Vec::new();
        run_install(&f, o2, false, &mut said).expect("upgrades");
        let said = String::from_utf8(said).expect("utf8");
        assert!(said.starts_with("Updated ") && said.contains("Hangar.app"), "{said}");
        assert!(
            t.path().join("kept/state/app-build").parent().is_some_and(|p| p.exists()) || t.path().join("kept").exists(),
            "built for the home it was built for"
        );
        // A named home wins; no app and `--if-installed` says nothing.
        let mut o3 = opts(&t.path().join("none"));
        o3.if_installed = true;
        let mut quiet = Vec::new();
        run_install(&Fake::new(), o3, true, &mut quiet).expect("nothing to do");
        assert!(quiet.is_empty());
        // Status.
        *f.installed.borrow_mut() = Some(ids(BUNDLE_ID));
        let mut lines = Vec::new();
        run_status(&f, &o, &mut lines).expect("status");
        assert!(String::from_utf8(lines).expect("utf8").starts_with("Installed: "));
        // The real host: a program that exists, one that fails, one that does not exist.
        let ok = System.run("echo", &["hi".to_string()]).expect("runs");
        assert!(ok.ok && ok.stdout == "hi\n" && ok.stderr.is_empty());
        assert!(!System.run("false", &[]).expect("runs").ok);
        assert!(System.run("/no/such/program", &[]).is_err());
        // Words that need a failure no test can make happen.
        let e = std::io::Error::other("busy");
        let said =
            restore_failed(&e, &std::io::Error::other("denied"), Path::new("/A/Hangar.app"), Path::new("/A/.Hangar.app.old.1")).to_string();
        assert!(said.contains("(busy)") && said.contains("(denied)") && said.contains("it is at /A/.Hangar.app.old.1"), "{said}");
        assert!(
            undeleted_note(Path::new("/A/.old"), &e).contains("/A/.old") && leftover_note(Path::new("/A/.old.2")).contains("/A/.old.2")
        );
    }

    #[test]
    fn a_bundle_without_a_plist_has_no_id_and_a_lock_that_cannot_be_opened_says_so() {
        let t = tempfile::tempdir().expect("tempdir");
        let f = Fake::new();
        std::fs::create_dir_all(t.path().join("App.app/Contents")).expect("bundle");
        assert_eq!(bundle_id(&f, &t.path().join("App.app")), None);
        std::fs::create_dir_all(t.path().join("home/state/app-install.lock")).expect("a folder where the lock file belongs");
        let e = lock_install(&t.path().join("home")).err().expect("refused").to_string();
        assert!(e.contains("cannot open") && e.contains("app-install.lock"), "{e}");
    }

    #[test]
    fn a_kill_that_fails_is_not_a_quit_and_the_real_host_can_wait() {
        let t = tempfile::tempdir().expect("tempdir");
        let o = opts(t.path());
        std::fs::create_dir_all(o.target()).expect("target");
        let mut f = Fake::new();
        *f.running.borrow_mut() = Some(format!("\"pid\"=4242\n\"LSBundlePath\"=\"{}\"\n", o.target().display()));
        f.fail = Some("kill");
        assert!(!quit_running(&f, &o.target()), "the app was not asked to quit");
        System.pause(1);
        assert!(System.macos() == cfg!(target_os = "macos"));
    }

    #[test]
    fn a_failed_swap_starts_the_old_app_again_and_leftovers_of_ours_are_swept_but_never_others() {
        let t = tempfile::tempdir().expect("tempdir");
        let o = opts(t.path());
        std::fs::create_dir_all(o.target().join("Contents")).expect("old");
        std::fs::write(o.target().join("Contents/Info.plist"), "old").expect("plist");
        // Leftovers of earlier installs: ours are removed, another app's under the same pattern, and this process's own stage, are not.
        let into = &o.into;
        for (name, ours) in [(".Hangar.app.new.1", true), (".Hangar.app.old.2", true), (".Hangar.app.new.3", false)] {
            std::fs::create_dir_all(into.join(name).join("Contents")).expect("left");
            std::fs::write(into.join(name).join("Contents/Info.plist"), if ours { "ours" } else { "theirs" }).expect("plist");
        }
        struct Mixed<'a>(&'a Fake);
        impl Host for Mixed<'_> {
            fn macos(&self) -> bool {
                true
            }
            fn pause(&self, _: u64) {}
            fn run(&self, program: &str, args: &[String]) -> std::io::Result<Ran> {
                // The id of a leftover is read from its own plist text: "ours" says Hangar's.
                if program == "plutil" && args[0] == "-extract" {
                    let text = std::fs::read_to_string(args.last().expect("path")).unwrap_or_default();
                    if text == "ours" {
                        return Ok(Ran { ok: true, stdout: format!("{BUNDLE_ID}\n"), stderr: String::new() });
                    }
                    if text == "theirs" {
                        return Ok(Ran { ok: true, stdout: "com.example.other\n".into(), stderr: String::new() });
                    }
                }
                if program == "ditto" {
                    return Ok(Ran { ok: true, stdout: String::new(), stderr: String::new() }); // copies nothing: the move in fails
                }
                self.0.run(program, args)
            }
        }
        let f = Fake::new();
        *f.installed.borrow_mut() = Some(ids(BUNDLE_ID));
        *f.running.borrow_mut() = Some(format!("\"pid\"=4242\n\"LSBundlePath\"=\"{}\"\n", o.target().display()));
        assert!(install(&Mixed(&f), &o).is_err());
        let log = f.log.borrow().join("\n");
        assert!(log.find("kill -TERM 4242") < log.rfind("open -g"), "the old app, quit for the swap, was opened again: {log}");
        assert!(o.target().join("Contents/Info.plist").exists(), "and is where it was");
        assert!(!into.join(".Hangar.app.new.1").exists(), "our staged copy is swept");
        assert!(into.join(".Hangar.app.old.2").exists(), "a set-aside copy may be the only one: never swept");
        assert!(into.join(".Hangar.app.new.3").exists(), "another app's folder under the same pattern is left");
    }

    #[test]
    fn remove_ends_the_session_even_when_the_folder_cannot_be_deleted_and_never_leaves_half_a_bundle() {
        let t = tempfile::tempdir().expect("tempdir");
        let o = opts(t.path());
        std::fs::create_dir_all(o.home.join("state")).expect("state");
        let token = hangar_engine::authority::connect_app(&o.home, "1").expect("session");
        std::fs::create_dir_all(o.target().join("Contents")).expect("app");
        std::fs::write(o.target().join("Contents/Info.plist"), "x").expect("plist");
        // A locked folder inside the bundle: the delete fails after the rename.
        let locked = o.target().join("Contents/locked");
        std::fs::create_dir_all(&locked).expect("locked");
        std::fs::write(locked.join("f"), "x").expect("f");
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).expect("lock");
        let f = Fake::new();
        *f.installed.borrow_mut() = Some(ids(BUNDLE_ID));
        let r = remove(&f, &o);
        // The folder was renamed first: the locked part is now under the set-aside name.
        let aside = std::fs::read_dir(&o.into)
            .expect("dir")
            .flatten()
            .map(|e| e.path())
            .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(".Hangar.app.old.")));
        if let Some(aside) = aside {
            std::fs::set_permissions(aside.join("Contents/locked"), std::fs::Permissions::from_mode(0o700)).expect("unlock");
            std::fs::remove_dir_all(&aside).expect("cleanup");
        }
        if r.is_ok() {
            return; // modes are not enforced for this user (root): nothing to show
        }
        assert!(r.expect_err("said").to_string().contains("could not be deleted"));
        assert!(!hangar_engine::authority::app_check(&o.home, &token), "the session ended all the same");
        assert!(!o.target().exists(), "the bundle is not left under its name, whole or in part");
    }

    #[test]
    fn an_upgrade_keeps_the_home_the_app_was_built_for() {
        let t = tempfile::tempdir().expect("tempdir");
        let o = opts(t.path());
        let f = Fake::new();
        assert_eq!(installed_home(&f, &o).expect("fine"), None, "nothing installed");
        std::fs::create_dir_all(o.target().join("Contents")).expect("bundle");
        std::fs::write(o.target().join("Contents/Info.plist"), "x").expect("plist");
        // There, but its plist cannot be read: refused, never a silent fall back to the default home.
        let e = installed_home(&f, &o).expect_err("unreadable").to_string();
        assert!(e.contains("cannot read") && e.contains("--home"), "{e}");
        *f.installed.borrow_mut() = Some(format!(r#"{{"CFBundleIdentifier":"{BUNDLE_ID}","HangarHome":"/custom/home"}}"#));
        assert_eq!(installed_home(&f, &o).expect("fine"), Some(PathBuf::from("/custom/home")));
        *f.installed.borrow_mut() = Some(format!(r#"{{"CFBundleIdentifier":"{BUNDLE_ID}","HangarHome":"relative"}}"#));
        assert!(installed_home(&f, &o).expect_err("no home").to_string().contains("--home"), "only an absolute path");
        *f.installed.borrow_mut() = Some(r#"{"CFBundleIdentifier":"com.example.other","HangarHome":"/x"}"#.into());
        assert_eq!(installed_home(&f, &o).expect("fine"), None, "another app's plist says nothing: install will say so");
    }

    #[test]
    fn if_installed_does_nothing_without_the_app_and_out_builds_without_installing() {
        let t = tempfile::tempdir().expect("tempdir");
        let mut o = opts(t.path());
        o.if_installed = true;
        let f = Fake::new();
        assert!(install(&f, &o).expect("fine").is_none());
        assert!(f.log.borrow().is_empty(), "nothing was run: {:?}", f.log.borrow());
        o.if_installed = false;
        o.out = Some(t.path().join("scratch"));
        let r = install(&f, &o).expect("builds").expect("report");
        assert_eq!(r.bundle, t.path().join("scratch/Hangar.app"));
        assert!(r.bundle.join("Contents/Info.plist").exists() && r.bundle.join("Contents/MacOS/Hangar").exists());
        assert!(t.path().join("scratch/hangar-menubar-src/main.swift").exists(), "the sources are in a folder of ours inside it");
        assert!(!o.into.exists() && !f.ran("ditto") && !f.ran("open -g") && !f.ran("lsappinfo"), "{:?}", f.log.borrow());
        for name in SOURCES.iter().map(|(n, _)| n) {
            assert!(t.path().join("scratch/hangar-menubar-src").join(name).exists(), "{name}");
        }
        // The folder given is neither removed nor re-moded.
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(t.path().join("scratch"), std::fs::Permissions::from_mode(0o755)).expect("chmod");
        std::fs::remove_dir_all(t.path().join("scratch/Hangar.app")).expect("rm");
        std::fs::remove_dir_all(t.path().join("scratch/hangar-menubar-src")).expect("rm");
        install(&f, &o).expect("again into the same empty folder");
        assert_eq!(std::fs::metadata(t.path().join("scratch")).expect("dir").permissions().mode() & 0o777, 0o755);
    }

    #[test]
    fn remove_quits_deletes_only_hangars_app_and_ends_its_session() {
        let t = tempfile::tempdir().expect("tempdir");
        let o = opts(t.path());
        std::fs::create_dir_all(o.home.join("state")).expect("state");
        let token = hangar_engine::authority::connect_app(&o.home, "1").expect("session");
        // Not installed: only the session goes.
        let f = Fake::new();
        assert!(!remove(&f, &o).expect("fine"));
        assert!(!hangar_engine::authority::app_check(&o.home, &token), "the session ends even without a bundle");
        // Another app under the name is left alone.
        std::fs::create_dir_all(o.target().join("Contents")).expect("mkdir");
        std::fs::write(o.target().join("Contents/Info.plist"), "x").expect("plist");
        let f = Fake::new();
        *f.installed.borrow_mut() = Some(ids("com.example.other"));
        let e = remove(&f, &o).expect_err("other").to_string();
        assert!(e.contains("com.example.other") && o.target().exists(), "{e}");
        let f = Fake::new();
        let e = remove(&f, &o).expect_err("no id").to_string();
        assert!(e.contains("bundle id none"), "{e}");
        // Ours: quit and deleted.
        let f = Fake::new();
        *f.running.borrow_mut() = Some(format!("\"pid\"=99\n\"LSBundlePath\"=\"{}\"\n", o.target().display()));
        *f.installed.borrow_mut() = Some(ids(BUNDLE_ID));
        assert!(remove(&f, &o).expect("removed") && !o.target().exists() && f.ran("kill -TERM 99"));
    }

    #[test]
    fn status_reads_the_installed_app_and_tells_ours_from_another() {
        let t = tempfile::tempdir().expect("tempdir");
        let o = opts(t.path());
        let f = Fake::new();
        let s = status(&f, &o);
        assert!(!s.installed && s.version.is_none() && s.last_used.is_none() && s.other_app.is_none());
        *f.installed.borrow_mut() =
            Some(format!(r#"{{"CFBundleIdentifier":"{BUNDLE_ID}","CFBundleShortVersionString":"0.9.0","HangarBinary":"/x/hangar"}}"#));
        std::fs::create_dir_all(o.home.join("state")).expect("state");
        hangar_engine::authority::connect_app(&o.home, "0.9.0").expect("session");
        let s = status(&f, &o);
        assert!(s.installed && s.version.as_deref() == Some("0.9.0") && s.binary.as_deref() == Some("/x/hangar") && s.last_used.is_some());
        *f.installed.borrow_mut() = Some(ids("com.example.other"));
        let s = status(&f, &o);
        assert!(!s.installed && s.other_app.as_deref() == Some("com.example.other"));
    }
}
