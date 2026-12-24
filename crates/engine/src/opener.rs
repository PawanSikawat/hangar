//! Handing the sign-in page to the Windows browser from WSL2 (#81).
//!
//! The rule everywhere is that the sign-in link never appears on a command line (`authority::redirect_page`:
//! the browser is given a private page that forwards to it). Programs on Windows can read each other's
//! arguments as local users can on Linux, so under WSL the link must not reach a Windows command line
//! either, and what is passed on is only the page's own path (a random name, no code in it): `wslview`
//! (from the `wslu` package) with the Linux path, and if that fails `explorer.exe` with the page's Windows path
//! (`wslpath -w`), both of which hand an `.html` file to the Windows default browser. Never
//! `cmd.exe /c start <url>`, `powershell Start-Process <url>` or `explorer.exe <url>`, which would carry the link.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Stdio;

/// How long a sign-in page stays: as long as the code it names is good for.
pub const PAGE_LIFETIME_SECS: u64 = 30;

/// A program to start and its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    /// `explorer.exe` exits with a failure status even when it opened what it was given, so only
    /// being started counts as success for it.
    pub any_exit_is_success: bool,
}

/// How the page was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// Nothing started.
    No,
    /// `wslview` said it opened it.
    Wslview,
    /// `explorer.exe` was started; it does not say whether a browser opened.
    Explorer,
}

impl Opened {
    /// Whether a program was started that may have opened a browser.
    pub fn started(self) -> bool {
        self != Opened::No
    }
}

/// What to say after `explorer.exe` was started: it cannot tell whether a browser opened.
pub const EXPLORER_NOTE: &str = "If no browser opened, run `hangar open --print` and paste the link into one.";

/// `wslview` with the page's Linux path, when it is installed (`has` says whether a program is on the `PATH`).
pub fn wslview_launch(page: &Path, has: impl Fn(&str) -> bool) -> Option<Launch> {
    has("wslview").then(|| Launch { program: "wslview".into(), args: vec![page.display().to_string()], any_exit_is_success: false })
}

/// `explorer.exe` with the page's Windows path (from `wslpath -w`), when both exist.
pub fn explorer_launch(windows_path: Option<&str>, has: impl Fn(&str) -> bool) -> Option<Launch> {
    let windows = windows_path.filter(|p| !p.is_empty())?;
    has("explorer.exe").then(|| Launch { program: "explorer.exe".into(), args: vec![windows.to_string()], any_exit_is_success: true })
}

/// The command that removes `page` after `secs` seconds: a shell that gets the path as its own argument (never
/// spliced into the script), so a name with odd characters is only a name. It is started in a session of its own
/// (`setsid`, else `nohup`) so that closing the terminal does not end it; it outlives `hangar open`.
pub fn cleanup_launch(page: &Path, secs: u64, has: impl Fn(&str) -> bool) -> Launch {
    let detach = ["setsid", "nohup"].into_iter().find(|p| has(p));
    let mut args: Vec<String> = detach.iter().map(|_| "sh".to_string()).collect();
    args.extend(["-c".into(), format!("sleep {secs}; rm -f -- \"$1\""), "hangar-remove-page".into(), page.display().to_string()]);
    Launch { program: detach.unwrap_or("sh").into(), args, any_exit_is_success: true }
}

/// `l` as a command with no input and no output, finding programs in `path_var` (this process's `PATH` when `None`).
fn command(l: &Launch, path_var: Option<&OsStr>) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(&l.program);
    c.args(&l.args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(p) = path_var {
        c.env("PATH", p);
    }
    c
}

/// Run `l` to its end; whether it counts as having opened the page.
async fn started(l: &Launch, path_var: &OsStr) -> bool {
    command(l, Some(path_var)).status().await.is_ok_and(|status| status.success() || l.any_exit_is_success)
}

/// The Windows path of a WSL path, as `wslpath -w` says it (`\\wsl.localhost\<distribution>\…` for a Linux folder,
/// `C:\…` for a drive), `None` when `wslpath` is missing or says nothing.
async fn windows_path_of(page: &Path, path_var: &OsStr) -> Option<String> {
    let out = tokio::process::Command::new("wslpath")
        .arg("-w")
        .arg(page)
        .env("PATH", path_var)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()
        .filter(|o| o.status.success())?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!text.is_empty() && !text.contains('\n')).then_some(text)
}

/// Open `page` (made by `redirect_page`) in the Windows browser: `wslview` first, and `explorer.exe` when that is not
/// installed or fails. `path_var` is the `PATH` to find programs in. With `remove_after` seconds the page is removed by
/// a detached command after that long (so it also goes when this process exits first); `None` leaves removing it to the
/// caller.
pub async fn open_on_wsl(page: &Path, path_var: &OsStr, remove_after: Option<u64>) -> Opened {
    if let Some(secs) = remove_after {
        // Before anything can fail: the page goes whatever happens next.
        let own_path = |name: &str| which::which(name).is_ok();
        let _ = command(&cleanup_launch(page, secs, own_path), None).spawn();
    }
    let has = |name: &str| which::which_in(name, Some(path_var), "/").is_ok();
    if let Some(view) = wslview_launch(page, has) {
        if started(&view, path_var).await {
            return Opened::Wslview;
        }
    }
    let windows = if has("explorer.exe") { windows_path_of(page, path_var).await } else { None };
    match explorer_launch(windows.as_deref(), has) {
        Some(explorer) if started(&explorer, path_var).await => Opened::Explorer,
        _ => Opened::No,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn present<'a>(names: &'a [&'a str]) -> impl Fn(&str) -> bool + 'a {
        move |n| names.contains(&n)
    }

    /// The argument list is the page's path (Linux or Windows), whichever program opens it, and the link is in none.
    #[test]
    fn the_opener_is_given_the_pages_path_and_never_the_link() {
        let t = tempfile::tempdir().expect("tempdir");
        let url = "http://127.0.0.1:7878/#auth=sekrettoken123";
        let page = crate::authority::redirect_page(t.path(), url).expect("page");
        let win = r"\\wsl.localhost\Ubuntu\home\sam\Hangar\state\open\0123.html";

        let view = wslview_launch(&page, present(&["wslview"])).expect("wslview");
        assert_eq!(view, Launch { program: "wslview".into(), args: vec![page.display().to_string()], any_exit_is_success: false });
        let explorer = explorer_launch(Some(win), present(&["explorer.exe"])).expect("explorer");
        assert_eq!(explorer, Launch { program: "explorer.exe".into(), args: vec![win.into()], any_exit_is_success: true });
        for l in [&view, &explorer, &cleanup_launch(&page, PAGE_LIFETIME_SECS, present(&["setsid"]))] {
            let all = format!("{} {}", l.program, l.args.join(" "));
            assert!(!all.contains("sekrettoken") && !all.contains("auth=") && !all.contains("http"), "{all}");
        }
        // The link is in the page, which only its owner can read.
        assert!(std::fs::read_to_string(&page).expect("page").contains("sekrettoken123"));

        assert_eq!(wslview_launch(&page, present(&[])), None);
        assert_eq!(explorer_launch(None, present(&["explorer.exe"])), None, "explorer needs the Windows path");
        assert_eq!(explorer_launch(Some(""), present(&["explorer.exe"])), None);
        assert_eq!(explorer_launch(Some(win), present(&[])), None, "no explorer.exe");
        assert!(Opened::Wslview.started() && Opened::Explorer.started() && !Opened::No.started());
    }

    /// The page's removal takes the path as an argument, never inside the script, and runs in a session of its own.
    #[test]
    fn removing_the_page_takes_the_path_as_an_argument_and_runs_in_its_own_session() {
        let page = Path::new("/h/state/open/a b'; rm -rf ~; '.html");
        let l = cleanup_launch(page, 30, present(&["setsid", "nohup"]));
        assert_eq!((l.program.as_str(), l.args[0].as_str(), l.args[1].as_str()), ("setsid", "sh", "-c"));
        assert_eq!(l.args[2], "sleep 30; rm -f -- \"$1\"");
        assert!(!l.args[2].contains("rm -rf") && l.args[4].contains("a b'; rm -rf ~; '.html"));
        let nohup = cleanup_launch(page, 30, present(&["nohup"]));
        assert_eq!((nohup.program.as_str(), nohup.args[0].as_str()), ("nohup", "sh"));
        let plain = cleanup_launch(page, 30, present(&[]));
        assert_eq!((plain.program.as_str(), plain.args[0].as_str(), plain.args.len()), ("sh", "-c", 4));
    }

    /// Stand-in `wslview`, `wslpath` and `explorer.exe`: each writes the arguments it was started with.
    /// (A shell script is right here: what is tested is starting external programs.)
    fn stand_ins(dir: &Path, names: &[&str], explorer_exit: i32) {
        use std::os::unix::fs::PermissionsExt as _;
        for name in names {
            let body = match *name {
                "wslpath" => "echo \"$@\" > \"$(dirname \"$0\")/wslpath.args\"\necho 'C:\\\\Users\\\\sam\\\\page.html'\n".to_string(),
                "explorer.exe" => format!("echo \"$@\" > \"$(dirname \"$0\")/explorer.args\"\nexit {explorer_exit}\n"),
                _ => format!("echo \"$@\" > \"$(dirname \"$0\")/{name}.args\"\n"),
            };
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}")).expect("stand-in");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
    }

    #[tokio::test]
    async fn wslview_is_started_with_the_pages_path_only() {
        let t = tempfile::tempdir().expect("tempdir");
        let bin = t.path().join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        stand_ins(&bin, &["wslview", "explorer.exe", "wslpath"], 1);
        let page = crate::authority::redirect_page(t.path(), "http://127.0.0.1:1/#auth=sekrettoken123").expect("page");
        let path_var = format!("{}:/usr/bin:/bin", bin.display());
        assert_eq!(open_on_wsl(&page, OsStr::new(&path_var), None).await, Opened::Wslview);
        let args = std::fs::read_to_string(bin.join("wslview.args")).expect("wslview ran");
        assert_eq!(args.trim(), page.display().to_string());
        assert!(!bin.join("explorer.args").exists() && !bin.join("wslpath.args").exists(), "nothing else was started");
        assert!(page.exists(), "no removal asked for: the caller's");
    }

    #[tokio::test]
    async fn explorer_gets_the_windows_path_and_counts_as_opened_whatever_it_exits_with() {
        let t = tempfile::tempdir().expect("tempdir");
        let bin = t.path().join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        stand_ins(&bin, &["explorer.exe", "wslpath"], 1);
        let page = crate::authority::redirect_page(t.path(), "http://127.0.0.1:1/#auth=sekrettoken123").expect("page");
        let path_var = format!("{}:/usr/bin:/bin", bin.display());
        assert_eq!(open_on_wsl(&page, OsStr::new(&path_var), None).await, Opened::Explorer, "explorer.exe reports 1 when it worked");
        assert_eq!(std::fs::read_to_string(bin.join("wslpath.args")).expect("wslpath").trim(), format!("-w {}", page.display()));
        let args = std::fs::read_to_string(bin.join("explorer.args")).expect("explorer ran");
        assert!(args.trim().ends_with(r"page.html") && !args.contains("sekrettoken") && !args.contains("http"), "{args}");
    }

    /// A `wslview` that fails is not the end: `explorer.exe` is tried with the Windows path.
    #[tokio::test]
    async fn a_failing_wslview_falls_back_to_explorer_and_nothing_opens_when_neither_can() {
        let t = tempfile::tempdir().expect("tempdir");
        let page = crate::authority::redirect_page(t.path(), "http://127.0.0.1:1/#auth=x").expect("page");
        let empty = t.path().join("empty");
        std::fs::create_dir_all(&empty).expect("dir");
        assert_eq!(open_on_wsl(&page, empty.as_os_str(), None).await, Opened::No, "nothing to open it with");

        // `explorer.exe` but a `wslpath` that says nothing.
        let bin = t.path().join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        stand_ins(&bin, &["explorer.exe"], 0);
        assert_eq!(open_on_wsl(&page, bin.as_os_str(), None).await, Opened::No, "no wslpath: no Windows path");

        // A `wslview` that fails (or cannot start) with an `explorer.exe` that works: explorer opens it.
        let both = t.path().join("both");
        std::fs::create_dir_all(&both).expect("dir");
        stand_ins(&both, &["explorer.exe", "wslpath"], 1);
        std::fs::write(both.join("wslview"), "#!/bin/sh\nexit 3\n").expect("script");
        std::fs::set_permissions(both.join("wslview"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("chmod");
        let path_var = format!("{}:/usr/bin:/bin", both.display());
        assert_eq!(open_on_wsl(&page, OsStr::new(&path_var), None).await, Opened::Explorer);
        std::fs::write(both.join("wslview"), "not a program\n").expect("script");
        std::fs::set_permissions(both.join("wslview"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("chmod");
        assert_eq!(open_on_wsl(&page, OsStr::new(&path_var), None).await, Opened::Explorer, "one that cannot be started too");

        // A failing `wslview` and no `explorer.exe`: not opened.
        let only = t.path().join("only");
        std::fs::create_dir_all(&only).expect("dir");
        std::fs::write(only.join("wslview"), "#!/bin/sh\nexit 3\n").expect("script");
        std::fs::set_permissions(only.join("wslview"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("chmod");
        assert_eq!(open_on_wsl(&page, only.as_os_str(), None).await, Opened::No);
    }

    #[tokio::test]
    async fn wslpath_output_that_is_not_one_line_is_no_path() {
        let t = tempfile::tempdir().expect("tempdir");
        let page = t.path().join("p.html");
        let bin = t.path().join("bin");
        std::fs::create_dir_all(&bin).expect("bin");
        stand_ins(&bin, &["wslpath"], 0);
        assert!(windows_path_of(&page, bin.as_os_str()).await.is_some());
        std::fs::write(bin.join("wslpath"), "#!/bin/sh\necho a\necho b\n").expect("script");
        assert_eq!(windows_path_of(&page, bin.as_os_str()).await, None);
        std::fs::write(bin.join("wslpath"), "#!/bin/sh\nexit 1\n").expect("script");
        assert_eq!(windows_path_of(&page, bin.as_os_str()).await, None);
    }

    /// The page goes after its time: the removal command, run with no wait, removes it, and `open_on_wsl` starts one.
    #[tokio::test]
    async fn the_page_is_removed_by_a_detached_command() {
        let t = tempfile::tempdir().expect("tempdir");
        let page = crate::authority::redirect_page(t.path(), "http://127.0.0.1:1/#auth=x").expect("page");
        // Run to its end here (`sh` alone: no session of its own to wait for).
        let l = cleanup_launch(&page, 0, present(&[]));
        assert!(command(&l, None).status().await.expect("sh").success());
        assert!(!page.exists());

        let page = crate::authority::redirect_page(t.path(), "http://127.0.0.1:1/#auth=y").expect("page");
        assert_eq!(open_on_wsl(&page, OsStr::new("/nonexistent"), Some(0)).await, Opened::No);
        for _ in 0..500 {
            if !page.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(!page.exists(), "removed by the command it started, though no browser was");
    }
}
