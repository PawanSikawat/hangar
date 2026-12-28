//! `hangar import <file>` (#89): read a bundle, show what it would do, and write only what is accepted, one tick at a
//! time. In a terminal each tick is asked, default no. Anywhere else it is a dry run that prints every key and writes only
//! the keys given with `--accept`. There is no blanket yes.

use std::collections::BTreeSet;
use std::io::{BufRead, Write};
use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use hangar_core::bundle::plan::{Choices, Pick, Tier};
use hangar_engine::Engine;
use hangar_engine::import::{ImportApply, ImportAsk, ImportView};

/// What the command line gave.
#[derive(Debug, Clone, Default)]
pub struct Args {
    pub file: PathBuf,
    pub id: Option<String>,
    pub accept: Vec<String>,
    pub not_secret: Vec<String>,
    /// `skill:id=home`, `guideline:id=local`, `knowledge:id=rename`, `action:id=rename`.
    pub pick: Vec<String>,
    /// Ask in the terminal instead of reading `--accept`.
    pub interactive: bool,
}

/// Outside text for one terminal line.
fn safe(text: &str) -> String {
    hangar_core::kindex::strip_hidden(text)
        .chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect()
}

fn ask(input: &mut dyn BufRead, out: &mut dyn Write, question: &str) -> Result<bool> {
    write!(out, "{question} [y/N] ")?;
    out.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    Ok(matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}

fn choices_of(picks: &[String]) -> Result<Choices> {
    let mut c = Choices::default();
    for p in picks {
        let (target, how) = p.split_once('=').with_context(|| format!("--pick {p}: write kind:id=choice"))?;
        let (kind, id) = target.split_once(':').with_context(|| format!("--pick {p}: write kind:id=choice"))?;
        let how = match how {
            "home" => Pick::Home,
            "local" => Pick::Local,
            "rename" => Pick::Rename,
            other => bail!("--pick {p}: `{other}` is not home, local or rename"),
        };
        let map = match kind {
            "skill" => &mut c.skills,
            "guideline" => &mut c.guidelines,
            "knowledge" => &mut c.knowledge,
            "action" => &mut c.actions,
            other => bail!("--pick {p}: `{other}` is not skill, guideline, knowledge or action"),
        };
        map.insert(id.to_string(), how);
    }
    Ok(c)
}

fn show(out: &mut dyn Write, v: &ImportView) -> Result<()> {
    writeln!(out, "\n{} -> `{}`", safe(&v.name), safe(&v.id))?;
    if !v.description.is_empty() {
        writeln!(out, "  {}", safe(&v.description))?;
    }
    writeln!(out, "  It arrives paused. {}", safe(&v.starts))?;
    for t in &v.analysis.ticks {
        let tier = if t.tier == Tier::RunsAsYou { "RUNS AS YOU" } else { "grant" };
        writeln!(out, "  [{tier}] {}  (key {})", safe(&t.words), t.id)?;
        for l in &t.detail {
            writeln!(out, "      {}", safe(l))?;
        }
        if let Some(n) = &t.note {
            writeln!(out, "      note: {}", safe(n))?;
        }
    }
    for c in &v.analysis.clashes {
        writeln!(out, "  {} `{}` differs from this home's: default {:?}", c.kind, safe(&c.id), c.default)?;
    }
    for n in &v.analysis.notes {
        writeln!(out, "  {}", safe(n))?;
    }
    for n in &v.needs_home {
        writeln!(out, "  needs: {}", safe(&n.message))?;
    }
    Ok(())
}

/// `hangar import` in a home. It is registered as working only while it writes (and while it looks again right before),
/// so a `serve` that is starting is not held up by the questions it asks, and never settles an import in the middle of
/// its write.
pub async fn in_home(home: &std::path::Path, input: &mut dyn BufRead, out: &mut dyn Write, args: &Args) -> Result<()> {
    let engine = Engine::builder(home).build().with_context(|| format!("cannot open {}", home.display()))?;
    run_with(&engine, Some(home), input, out, args).await
}

#[cfg(test)]
pub async fn run(engine: &Engine, input: &mut dyn BufRead, out: &mut dyn Write, args: &Args) -> Result<()> {
    run_with(engine, None, input, out, args).await
}

async fn run_with(
    engine: &Engine,
    home: Option<&std::path::Path>,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    args: &Args,
) -> Result<()> {
    let text = std::fs::read(&args.file).with_context(|| format!("cannot read {}", args.file.display()))?;
    if text.len() > hangar_core::bundle::MAX_FILE_BYTES {
        bail!("{} is larger than a bundle may be", args.file.display());
    }
    let text = String::from_utf8(text).map_err(|_| anyhow::anyhow!("{} is not text", args.file.display()))?;
    let mut choices = choices_of(&args.pick)?;
    let mut not_secret: BTreeSet<String> = args.not_secret.iter().cloned().collect();
    let mut ask_for = ImportAsk { text: Some(text), id: args.id.clone(), choices: choices.clone(), ..ImportAsk::default() };
    let mut view = engine.import_preview(&ask_for).await.map_err(|e| anyhow::anyhow!("{}", safe(&e.to_string())))?;
    ask_for =
        ImportAsk { text: None, pid: Some(view.pid.clone()), id: Some(view.id.clone()), choices: choices.clone(), ..ImportAsk::default() };
    show(out, &view)?;

    if args.interactive {
        // A clash: keep the default, or the other way.
        for c in view.analysis.clashes.clone() {
            let other = c.options.iter().copied().find(|o| *o != c.default).unwrap_or(c.default);
            if other != c.default
                && ask(
                    input,
                    out,
                    &format!("{} `{}` differs from this home's. Use {other:?} instead of {:?}?", c.kind, safe(&c.id), c.default),
                )?
            {
                let map = match c.kind {
                    "skill" => &mut choices.skills,
                    "guideline" => &mut choices.guidelines,
                    "knowledge" => &mut choices.knowledge,
                    _ => &mut choices.actions,
                };
                map.insert(c.id.clone(), other);
            }
        }
    }
    ask_for.choices = choices.clone();
    view = engine.import_preview(&ask_for).await.map_err(|e| anyhow::anyhow!("{}", safe(&e.to_string())))?;
    for f in view.findings.clone() {
        if args.interactive && ask(input, out, &format!("{} looks random, like a key. Is it NOT a secret?", safe(&f.describe())))? {
            not_secret.insert(f.key);
        } else if !args.interactive {
            writeln!(out, "  {} (key {})", safe(&f.describe()), f.key)?;
        }
    }
    ask_for.not_secret = not_secret.iter().cloned().collect();
    let mut accepted: BTreeSet<String> = BTreeSet::new();
    if args.interactive {
        for t in &view.analysis.ticks {
            if t.needs.iter().any(|n| !accepted.contains(n)) {
                writeln!(out, "  skipped: {} (it needs the step before it)", safe(&t.words))?;
                continue;
            }
            let what = if t.tier == Tier::RunsAsYou {
                format!("Let it run as you: {}", safe(&t.words))
            } else {
                format!("Allow: {}", safe(&t.words))
            };
            if ask(input, out, &what)? {
                accepted.insert(t.id.clone());
            }
        }
    } else {
        accepted.extend(args.accept.iter().cloned());
        if args.accept.is_empty() {
            writeln!(out, "\nNothing was written. Run again with --accept <key> for each line you allow.")?;
            return Ok(());
        }
    }
    ask_for.ticked = Some(accepted.iter().cloned().collect());
    view = engine.import_preview(&ask_for).await.map_err(|e| anyhow::anyhow!("{}", safe(&e.to_string())))?;
    if let Some(b) = &view.blocked {
        bail!("not imported: {}", safe(&b.message));
    }
    if args.interactive
        && !ask(
            input,
            out,
            &format!("Import `{}` paused, with {} of {} allowed?", safe(&view.id), accepted.len(), view.analysis.ticks.len()),
        )?
    {
        writeln!(out, "Nothing was written.")?;
        return Ok(());
    }
    // From here to the end of the write the home is registered as working; what was shown must still be what is there.
    let _working = match home {
        Some(h) => Some(hangar_engine::authority::hold_foreground(h).await?),
        None => None,
    };
    let fresh = engine.import_preview(&ask_for).await.map_err(|e| anyhow::anyhow!("{}", safe(&e.to_string())))?;
    if fresh.hash != view.hash {
        bail!("this home changed while you were deciding; nothing was written: run the import again");
    }
    let done = engine
        .import_apply(&ImportApply {
            pid: view.pid.clone(),
            id: view.id.clone(),
            ticked: accepted.into_iter().collect(),
            choices,
            not_secret: not_secret.into_iter().collect(),
            hash: view.hash.clone(),
        })
        .await
        .map_err(|e| anyhow::anyhow!("{}", safe(&e.to_string())))?;
    writeln!(out, "Imported `{}` paused. Switch it on when you have read it.", safe(&done.id))?;
    for k in &done.reindex {
        writeln!(out, "  The knowledge pack `{}` waits for your Reindex.", safe(k))?;
    }
    for l in &done.left_out {
        writeln!(out, "  left out: {}", safe(l))?;
    }
    for c in &done.checks {
        writeln!(out, "  check: {}", safe(c))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use hangar_store::Store;

    use super::*;

    fn write(root: &std::path::Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn engine(root: &std::path::Path) -> Engine {
        Engine::builder(root).store(Store::in_memory().expect("store")).build().expect("engine")
    }

    /// A bundle of an automation with a global skill, so a clash can be picked.
    async fn bundle(dir: &std::path::Path) -> PathBuf {
        let src = dir.join("src");
        write(&src, "hangar.yaml", "min_free_disk_gb: 0\n");
        write(&src, "skills/verify/SKILL.md", "---\nname: Verify\ndescription: V.\n---\nTheirs.\n");
        write(
            &src,
            "automations/review/automation.yaml",
            "name: Review\nskills: [verify]\ncapabilities: { network: [api.example.org] }\npermissions: { default: never, notify: approve }\n",
        );
        write(&src, "actions.yaml", "notify:\n  name: Notify\n  type: manual\n");
        write(&src, "guidelines/voice.md", "# Voice\n\nBaseline 9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d2e1f0a.\n");
        let e = engine(&src);
        std::fs::write(src.join("automations/review/automation.yaml"), "name: Review\nskills: [verify]\nguidelines: [voice]\ncapabilities: { network: [api.example.org] }\npermissions: { default: never, notify: approve }\n").expect("write");
        e.reload();
        let key = e.export_preview("review", &Default::default()).expect("preview").findings[0].key.clone();
        let opts = hangar_engine::bundle::ExportOptions { not_secret: [key].into(), ..Default::default() };
        let out = dir.join("review.hangar.yaml");
        e.export_automation("review", &opts, Some(&out)).await.expect("exports");
        out
    }

    fn target(dir: &std::path::Path) -> Engine {
        let r = dir.join("dst");
        write(&r, "hangar.yaml", "min_free_disk_gb: 0\n");
        write(&r, "skills/verify/SKILL.md", "---\nname: Verify\ndescription: V.\n---\nMine.\n");
        engine(&r)
    }

    fn args(file: PathBuf, interactive: bool) -> Args {
        Args { file, interactive, ..Args::default() }
    }

    #[tokio::test]
    async fn in_a_terminal_every_tick_is_asked_and_a_no_writes_nothing() {
        let t = tempfile::tempdir().expect("tempdir");
        let file = bundle(t.path()).await;
        let e = target(t.path());
        // The skill clash (no), the random string (yes, not a secret), every tick (yes: the added action, its policy, the host), then the last question (no).
        let mut out = Vec::new();
        let answers = "n\ny\ny\ny\ny\nn\n".to_string();
        run(&e, &mut Cursor::new(answers), &mut out, &args(file.clone(), true)).await.expect("runs");
        let out = String::from_utf8(out).expect("utf8");
        assert!(out.contains("It arrives paused") && out.contains("Allow:") && out.contains("Nothing was written"), "{out}");
        assert!(e.registry().automations.is_empty());
        // Yes to everything, and the clash switched to the home's skill.
        let mut out = Vec::new();
        let answers = "y\ny\ny\ny\ny\ny\n".to_string();
        run(&e, &mut Cursor::new(answers), &mut out, &args(file, true)).await.expect("runs");
        let out = String::from_utf8(out).expect("utf8");
        assert!(out.contains("Imported `review` paused"), "{out}");
        assert!(!t.path().join("dst/automations/review/skills").exists(), "the home's skill was chosen, so no local copy");
        assert!(e.store().trigger_state("review").await.expect("state").paused);
    }

    #[tokio::test]
    async fn picks_and_accepts_are_read_from_the_command_line() {
        let t = tempfile::tempdir().expect("tempdir");
        let file = bundle(t.path()).await;
        let e = target(t.path());
        // A dry run prints the keys and the finding to confirm.
        let mut out = Vec::new();
        run(&e, &mut Cursor::new(""), &mut out, &args(file.clone(), false)).await.expect("runs");
        let out = String::from_utf8(out).expect("utf8");
        assert!(out.contains("Nothing was written") && out.contains("random-looking"), "{out}");
        let keys: Vec<String> =
            out.lines().filter_map(|l| l.split("(key ").nth(1)).filter_map(|s| s.split(')').next()).map(String::from).collect();
        let (finding, ticks) = keys.split_last().expect("keys");
        let a = Args {
            file,
            accept: ticks.to_vec(),
            not_secret: vec![finding.clone()],
            pick: vec!["skill:verify=local".into()],
            id: Some("mine".into()),
            interactive: false,
        };
        let mut out = Vec::new();
        run(&e, &mut Cursor::new(""), &mut out, &a).await.expect("imports");
        assert!(String::from_utf8(out).expect("utf8").contains("Imported `mine` paused"));
        assert!(t.path().join("dst/automations/mine/skills/verify/SKILL.md").exists(), "the local copy was picked");
        for bad in ["skill:verify", "x:verify=home", "skill:verify=nope"] {
            let e2 = Args { pick: vec![bad.into()], ..a.clone() };
            assert!(run(&e, &mut Cursor::new(""), &mut Vec::new(), &e2).await.is_err(), "{bad}");
        }
        let missing = Args { file: t.path().join("nope.yaml"), ..a };
        assert!(run(&e, &mut Cursor::new(""), &mut Vec::new(), &missing).await.is_err());
    }

    #[tokio::test]
    async fn declining_every_tick_and_saying_yes_at_the_end_imports_with_no_reach() {
        let t = tempfile::tempdir().expect("tempdir");
        let file = bundle(t.path()).await;
        let e = target(t.path());
        let mut out = Vec::new();
        // The clash (no), the random string (yes, not a secret), all three ticks (no), the last question (yes).
        run(&e, &mut Cursor::new("n\ny\nn\nn\nn\ny\n"), &mut out, &args(file, true)).await.expect("runs");
        let out = String::from_utf8(out).expect("utf8");
        assert!(out.contains("Imported `review` paused") && out.contains("with 0 of 3 allowed"), "{out}");
        let spec = &e.registry().automations["review"].spec;
        assert!(spec.capabilities.network.hosts().is_empty());
        assert_eq!(spec.permissions.policy_for("notify"), hangar_core::enums::Policy::Never);
    }

    /// Answers "no" to everything, and looks at the home's foreground lock the first time it is asked.
    struct Probe {
        home: PathBuf,
        saw_it_held: bool,
        asked: bool,
        inner: Cursor<String>,
    }

    impl std::io::Read for Probe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.inner.read(buf)
        }
    }

    impl BufRead for Probe {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            if !self.asked {
                self.asked = true;
                self.saw_it_held =
                    matches!(hangar_engine::authority::recovery_gate(&self.home), Err(hangar_engine::authority::LockError::Foreground(_)));
            }
            self.inner.fill_buf()
        }

        fn consume(&mut self, amt: usize) {
            self.inner.consume(amt);
        }
    }

    #[tokio::test]
    async fn an_import_in_a_home_is_registered_as_working_only_while_it_writes() {
        let t = tempfile::tempdir().expect("tempdir");
        let file = bundle(t.path()).await;
        let _ = target(t.path());
        let home = t.path().join("dst");
        let mut probe =
            Probe { home: home.clone(), saw_it_held: false, asked: false, inner: Cursor::new("n\ny\ny\ny\ny\nn\n".to_string()) };
        let mut out = Vec::new();
        in_home(&home, &mut probe, &mut out, &args(file, true)).await.expect("runs");
        assert!(probe.asked && !probe.saw_it_held, "a starting serve is not held up by the questions");
        // A tool another test starts at this moment may hold a copy of the lock until it has exec'd: wait for that to pass.
        let mut free = false;
        for _ in 0..60_000 {
            if hangar_engine::authority::recovery_gate(&home).is_ok() {
                free = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(free, "and the registration ends with it");
        // Saying yes writes (under the registration), and the registration is over afterwards too.
        let mut yes = Probe { home: home.clone(), saw_it_held: false, asked: false, inner: Cursor::new("n\ny\ny\ny\ny\ny\n".to_string()) };
        let file = t.path().join("review.hangar.yaml");
        let mut out = Vec::new();
        in_home(&home, &mut yes, &mut out, &args(file, true)).await.expect("imports");
        assert!(String::from_utf8(out).expect("utf8").contains("Imported `review` paused"));
        let mut free = false;
        for _ in 0..60_000 {
            if hangar_engine::authority::recovery_gate(&home).is_ok() {
                free = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(free);
    }

    #[test]
    fn every_kind_and_choice_of_a_pick_is_read() {
        let c = choices_of(&["skill:a=local".into(), "guideline:b=home".into(), "knowledge:c=rename".into(), "action:d=rename".into()])
            .expect("reads");
        assert_eq!(
            (c.skills["a"], c.guidelines["b"], c.knowledge["c"], c.actions["d"]),
            (Pick::Local, Pick::Home, Pick::Rename, Pick::Rename)
        );
    }

    #[tokio::test]
    async fn a_file_too_big_for_a_bundle_is_not_read() {
        let t = tempfile::tempdir().expect("tempdir");
        let big = t.path().join("big.hangar.yaml");
        std::fs::write(&big, vec![b'a'; hangar_core::bundle::MAX_FILE_BYTES + 1]).expect("write");
        let e = target(t.path());
        let err = run(&e, &mut Cursor::new(""), &mut Vec::new(), &args(big, false)).await.expect_err("refused");
        assert!(err.to_string().contains("larger than a bundle"), "{err}");
    }

    /// A bundle that needs a connector this home lacks, with a step earned elsewhere, a pack and a note.
    async fn demanding(dir: &std::path::Path) -> PathBuf {
        let src = dir.join("src2");
        write(&src, "hangar.yaml", "min_free_disk_gb: 0\n");
        write(&src, "actions.yaml", "notify:\n  name: Notify\n  type: manual\n");
        write(&src, "knowledge/docs/knowledge.yaml", "name: Docs\nsources: [{ type: dir, path: ~/docs }]\naccess: both\n");
        write(
            &src,
            "automations/watch/automation.yaml",
            "name: Watch\nknowledge: [docs]\ncapabilities: { connectors: { ghost: read } }\npermissions: { default: never, notify: auto }\nhealth: [{ name: ok, command: [true] }]\n",
        );
        let out = dir.join("watch.hangar.yaml");
        engine(&src).export_automation("watch", &Default::default(), Some(&out)).await.expect("exports");
        out
    }

    #[tokio::test]
    async fn the_listing_names_notes_and_what_the_home_lacks_and_a_step_that_needs_another_is_skipped() {
        let t = tempfile::tempdir().expect("tempdir");
        let file = demanding(t.path()).await;
        let e = target(t.path());
        let mut out = Vec::new();
        run(&e, &mut Cursor::new(""), &mut out, &args(file.clone(), false)).await.expect("dry run");
        let out = String::from_utf8(out).expect("utf8");
        assert!(out.contains("RUNS AS YOU") && out.contains("note: ") && out.contains("needs: "), "{out}");
        // Interactively: no to the first tick of the policy, so the step above it is skipped; yes to the rest and to the end.
        let mut out = Vec::new();
        let answers = format!("n\n{}", "y\n".repeat(20));
        run(&e, &mut Cursor::new(answers), &mut out, &args(file, true)).await.expect("imports");
        let out = String::from_utf8(out).expect("utf8");
        assert!(out.contains("skipped:") && out.contains("Let it run as you") && out.contains("waits for your Reindex"), "{out}");
    }
}
