//! A run's directory.
//!
//! ```text
//! runs/<run-id>/
//!   prompt.md            the task prompt, as sent
//!   system-prompt.md     the appended system prompt, as sent
//!   transcript.jsonl     the executor's output, line by line
//!   workspace/           the agent's working directory
//!     .claude/skills/    copies of every linked skill (a snapshot of the
//!                        versions this run used)
//! ```

use std::path::{Path, PathBuf};

use hangar_core::registry::Resolved;

pub const PROMPT_FILE: &str = "prompt.md";
pub const SYSTEM_PROMPT_FILE: &str = "system-prompt.md";
pub const TRANSCRIPT_FILE: &str = "transcript.jsonl";
pub const WORKSPACE_DIR: &str = "workspace";

/// Paths of one run's directory.
#[derive(Debug, Clone)]
pub struct RunDir {
    pub root: PathBuf,
}

impl RunDir {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
    pub fn workspace(&self) -> PathBuf {
        self.root.join(WORKSPACE_DIR)
    }
    pub fn transcript(&self) -> PathBuf {
        self.root.join(TRANSCRIPT_FILE)
    }

    /// Create the directory, snapshot the skills and record the prompts.
    pub fn prepare(&self, r: &Resolved<'_>, prompt: &str, system_prompt: &str) -> std::io::Result<()> {
        let skills = self.workspace().join(".claude").join("skills");
        std::fs::create_dir_all(&skills)?;
        for skill in &r.skills {
            if let Some(src) = skill.path.parent() {
                copy_dir(src, &skills.join(&skill.id))?;
            }
        }
        std::fs::write(self.root.join(PROMPT_FILE), prompt)?;
        std::fs::write(self.root.join(SYSTEM_PROMPT_FILE), system_prompt)?;
        Ok(())
    }
}

/// Copy a directory tree (files and subdirectories; symlinks are followed,
/// but a folder already being copied is skipped, so a symlink loop ends).
fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    copy_tree(src, dst, &mut Vec::new())
}

fn copy_tree(src: &Path, dst: &Path, open: &mut Vec<std::path::PathBuf>) -> std::io::Result<()> {
    let real = std::fs::canonicalize(src)?;
    if open.contains(&real) {
        return Ok(());
    }
    open.push(real);
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let to = dst.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &to, open)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    open.pop();
    Ok(())
}

/// Read a transcript from line `from` on. Returns the lines and the next offset.
pub fn read_transcript(path: &Path, from: usize, max: usize) -> std::io::Result<(Vec<String>, usize)> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((vec![], from)),
        Err(e) => return Err(e),
    };
    let lines: Vec<String> = text.lines().skip(from).take(max).map(String::from).collect();
    let next = from + lines.len();
    Ok((lines, next))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hangar_core::Registry;
    use std::fs;

    #[test]
    fn prepare_snapshots_skills_and_prompts() {
        let t = tempfile::tempdir().expect("tempdir");
        let home = t.path().join("home");
        fs::create_dir_all(home.join("skills/verify/scripts")).expect("mkdir");
        fs::write(home.join("skills/verify/SKILL.md"), "# Verify\n\nx").expect("write");
        fs::write(home.join("skills/verify/scripts/check.sh"), "echo hi").expect("write");
        std::os::unix::fs::symlink(home.join("skills/verify"), home.join("skills/verify/scripts/loop")).expect("symlink");
        fs::create_dir_all(home.join("automations/a")).expect("mkdir");
        fs::write(home.join("automations/a/automation.yaml"), "name: A\nskills: [verify]").expect("write");
        let reg = Registry::load(&home);
        let rd = RunDir::new(t.path().join("runs/r1"));
        rd.prepare(&reg.resolve("a").expect("resolves"), "task", "system").expect("prepares");
        assert!(rd.workspace().join(".claude/skills/verify/scripts/check.sh").is_file());
        assert!(!rd.workspace().join(".claude/skills/verify/scripts/loop/scripts").exists(), "a symlink loop is not followed");
        assert_eq!(fs::read_to_string(rd.root.join(PROMPT_FILE)).expect("read"), "task");
    }

    #[test]
    fn transcripts_read_in_pages() {
        let t = tempfile::tempdir().expect("tempdir");
        let p = t.path().join("t.jsonl");
        assert_eq!(read_transcript(&p, 0, 10).expect("missing is empty"), (vec![], 0));
        fs::write(&p, "a\nb\nc\n").expect("write");
        assert_eq!(read_transcript(&p, 1, 1).expect("reads"), (vec!["b".to_string()], 2));
        assert_eq!(read_transcript(&p, 3, 10).expect("reads"), (vec![], 3));
    }
}
