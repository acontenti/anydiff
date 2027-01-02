use std::fs;
use std::path::PathBuf;
use std::process::Command;

use tempfile::TempDir;

/// A Git repository in a temporary folder that is deleted on drop.
///
/// Git runs without the system and global config of the machine.
/// Author and committer dates are fixed, so the same steps always give the same commit hashes.
pub struct TestRepo {
    dir: TempDir,
    global_config: PathBuf,
}

impl TestRepo {
    /// Creates an empty repository with `main` as the current branch.
    pub fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("anydiff-test-")
            .tempdir()
            .expect("create temp folder");
        let global_config = dir.path().join(".gitconfig-test");
        fs::write(&global_config, "").expect("write empty global git config");

        let repo_dir = dir.path().join("repo");
        fs::create_dir(&repo_dir).expect("create repo folder");

        let repo = TestRepo { dir, global_config };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.name", "anydiff test"]);
        repo.git(&["config", "user.email", "test@anydiff.invalid"]);
        repo.git(&["config", "core.autocrlf", "false"]);
        repo
    }

    /// The working tree folder.
    pub fn path(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    /// Writes a file in the working tree and creates its parent folders.
    pub fn write(&self, rel: &str, content: &str) -> &Self {
        let path = self.path().join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent folders");
        }
        fs::write(&path, content).expect("write file");
        self
    }

    /// Reads a file from the working tree.
    pub fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.path().join(rel)).expect("read file")
    }

    /// Removes a file with `git rm`.
    pub fn remove(&self, rel: &str) -> &Self {
        self.git(&["rm", "-q", rel]);
        self
    }

    /// Moves a file with `git mv` and creates the target folders.
    pub fn rename(&self, from: &str, to: &str) -> &Self {
        if let Some(parent) = self.path().join(to).parent() {
            fs::create_dir_all(parent).expect("create parent folders");
        }
        self.git(&["mv", from, to]);
        self
    }

    /// Stages every change and commits it. Returns the full commit hash.
    pub fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Creates a branch at the current commit and checks it out.
    pub fn branch(&self, name: &str) -> &Self {
        self.git(&["checkout", "-q", "-b", name]);
        self
    }

    /// Checks out an existing branch or commit.
    pub fn checkout(&self, rev: &str) -> &Self {
        self.git(&["checkout", "-q", rev]);
        self
    }

    /// Runs git in the working tree and returns its trimmed stdout. Panics if git fails.
    pub fn git(&self, args: &[&str]) -> String {
        self.run(args, true)
    }

    /// Runs a git command that is expected to fail, such as a merge with conflicts.
    pub fn git_fails(&self, args: &[&str]) -> String {
        self.run(args, false)
    }

    fn run(&self, args: &[&str], succeeds: bool) -> String {
        let mut command = Command::new("git");
        // Variables such as GIT_AUTHOR_NAME or GIT_CONFIG_COUNT set by a CI or a
        // sandbox would override the config of the test repository.
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        let output = command
            .args(args)
            .current_dir(self.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &self.global_config)
            .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
            .output()
            .expect("run git");
        assert!(
            output.status.success() == succeeds,
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout)
            .expect("git output is UTF-8")
            .trim()
            .to_string()
    }
}

impl Default for TestRepo {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commits_branches_and_renames() {
        let repo = TestRepo::new();
        repo.write("src/a.txt", "one\ntwo\nthree\n");
        let first = repo.commit("add a");

        repo.branch("feature");
        repo.rename("src/a.txt", "lib/b.txt");
        repo.write("lib/b.txt", "one\ntwo\nthree\nfour\n");
        repo.commit("move a to b");

        repo.checkout("main");
        assert_eq!(repo.git(&["rev-parse", "HEAD"]), first);
        assert_eq!(repo.read("src/a.txt"), "one\ntwo\nthree\n");

        let renames = repo.git(&["diff", "--name-status", "-M", "main", "feature"]);
        assert!(
            renames.starts_with('R'),
            "expected a rename, got {renames:?}"
        );
        assert!(renames.ends_with("src/a.txt\tlib/b.txt"));

        let history = repo.git(&[
            "log",
            "--follow",
            "--format=%s",
            "feature",
            "--",
            "lib/b.txt",
        ]);
        assert_eq!(history, "move a to b\nadd a");
    }

    #[test]
    fn same_steps_give_same_hashes() {
        let make = || {
            let repo = TestRepo::new();
            repo.write("x.txt", "x\n");
            repo.commit("x")
        };
        assert_eq!(make(), make());
    }

    #[test]
    fn repo_is_deleted_on_drop() {
        let path = {
            let repo = TestRepo::new();
            assert!(repo.path().exists());
            repo.path()
        };
        assert!(!path.exists());
    }
}
