use std::fs;
use std::process::{Command, Output};

use anydiff_core::{Locator, Source};
use anydiff_testutil::TestRepo;

fn anydiff(repo: &TestRepo, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_anydiff"))
        .args(args)
        .current_dir(repo.path())
        .output()
        .expect("run anydiff")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

#[test]
fn diff_between_revisions() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\ntwo\nthree\n");
    repo.commit("first");
    repo.write("a.txt", "one\n2\nthree\n");
    repo.commit("second");

    let output = anydiff(&repo, &["--print", "a.txt@HEAD~1", "a.txt@HEAD"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        "--- a.txt@HEAD~1\n+++ a.txt@HEAD\n@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n"
    );
}

#[test]
fn diff_equal_files_exits_zero() {
    let repo = TestRepo::new();
    repo.write("a.txt", "same\n");
    repo.commit("first");
    let output = anydiff(&repo, &["--print", "a.txt", "a.txt@HEAD"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");
}

#[test]
fn the_null_device_is_an_empty_side() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\ntwo\n");
    let null = if cfg!(windows) { "nul" } else { "/dev/null" };

    let added = anydiff(&repo, &["--print", null, "a.txt"]);
    assert_eq!(added.status.code(), Some(1), "{}", stderr(&added));
    assert!(
        stdout(&added).ends_with("+one\n+two\n"),
        "{}",
        stdout(&added)
    );

    let deleted = anydiff(&repo, &["--print", "a.txt", null]);
    assert_eq!(deleted.status.code(), Some(1), "{}", stderr(&deleted));
    assert!(
        stdout(&deleted).ends_with("-one\n-two\n"),
        "{}",
        stdout(&deleted)
    );
}

#[test]
fn diff_disk_against_file_in_other_repository() {
    let one = TestRepo::new();
    one.write("lib/x.c", "int x;\n");
    one.commit("x");
    let two = TestRepo::new();
    two.write("src/x.c", "int y;\n");
    two.commit("y");

    let other = format!("{}@main", two.path().join("src/x.c").display());
    let output = anydiff(&one, &["--print", "-U", "0", "lib/x.c", &other]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).ends_with("@@ -1 +1 @@\n-int x;\n+int y;\n"));
}

#[test]
fn line_endings_are_ignored_with_a_note() {
    let repo = TestRepo::new();
    repo.write("lf.txt", "a\nb\n")
        .write("crlf.txt", "a\r\nb\r\n");
    let output = anydiff(&repo, &["--print", "lf.txt", "crlf.txt"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stderr(&output).contains("line endings differ (LF and CRLF)"));

    let strict = anydiff(&repo, &["--print", "--strict-eol", "lf.txt", "crlf.txt"]);
    assert_eq!(strict.status.code(), Some(1));
}

#[test]
fn whitespace_flags() {
    let repo = TestRepo::new();
    repo.write("a.txt", "x = 1\n")
        .write("b.txt", "  x  =  1  \n");
    assert_eq!(
        anydiff(&repo, &["--print", "a.txt", "b.txt"]).status.code(),
        Some(1)
    );
    assert_eq!(
        anydiff(&repo, &["--print", "-w", "a.txt", "b.txt"])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        anydiff(&repo, &["--print", "--trim-whitespace", "a.txt", "b.txt"])
            .status
            .code(),
        Some(1)
    );
}

#[test]
fn encodings_are_compared_as_text() {
    let repo = TestRepo::new();
    repo.write("utf8.txt", "caffè\n");
    let mut utf16 = vec![0xFF, 0xFE];
    for unit in "caffè\n".encode_utf16() {
        utf16.extend_from_slice(&unit.to_le_bytes());
    }
    fs::write(repo.path().join("utf16.txt"), utf16).unwrap();
    let output = anydiff(&repo, &["--print", "utf8.txt", "utf16.txt"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stderr(&output).contains("encodings differ: UTF-8 and UTF-16LE with BOM"));
}

#[test]
fn binary_files() {
    let repo = TestRepo::new();
    fs::write(repo.path().join("a.bin"), b"\x00\x01").unwrap();
    fs::write(repo.path().join("b.bin"), b"\x00\x02").unwrap();
    let output = anydiff(&repo, &["--print", "a.bin", "b.bin"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "Binary files a.bin and b.bin differ\n");
    assert_eq!(
        anydiff(&repo, &["--print", "a.bin", "a.bin"]).status.code(),
        Some(0)
    );
}

#[test]
fn errors_exit_two() {
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n");
    repo.commit("a");
    let output = anydiff(&repo, &["--print", "a.txt", "missing.txt"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("missing.txt does not exist"));
    assert_eq!(
        anydiff(&repo, &["--print", ".", "a.txt"]).status.code(),
        Some(2)
    );
}

#[test]
fn color_always_marks_changed_words() {
    let repo = TestRepo::new();
    repo.write("a.txt", "let x = 1;\n")
        .write("b.txt", "let y = 1;\n");
    let output = anydiff(&repo, &["--print", "--color", "always", "a.txt", "b.txt"]);
    let text = stdout(&output);
    assert!(
        text.contains("\x1b[31m-let \x1b[7mx\x1b[27m = 1;\x1b[0m"),
        "{text:?}"
    );
    assert!(
        text.contains("\x1b[32m+let \x1b[7my\x1b[27m = 1;\x1b[0m"),
        "{text:?}"
    );
}

fn moved_repo() -> TestRepo {
    let repo = TestRepo::new();
    let body: String = (0..10).map(|i| format!("line {i}\n")).collect();
    repo.write("src/a.txt", &body)
        .write("src/b.txt", "b\n")
        .write("same.txt", "same\n");
    repo.commit("first");
    repo.rename("src/a.txt", "lib/a.txt");
    repo.write("src/b.txt", "changed\n");
    repo.commit("second");
    repo
}

#[test]
fn compare_text() {
    let repo = moved_repo();
    let output = anydiff(&repo, &["--print", "--color", "never", "@HEAD~1", "@HEAD"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        stdout(&output),
        "R100  src/a.txt -> lib/a.txt\nM     src/b.txt\n"
    );
    assert_eq!(stderr(&output), "1 modified, 1 moved, 1 equal\n");

    let all = anydiff(
        &repo,
        &["--print", "--all", "--color", "never", "@HEAD~1", "@HEAD"],
    );
    assert!(stdout(&all).contains("=     same.txt\n"));
}

#[test]
fn compare_json() {
    let repo = moved_repo();
    let output = anydiff(&repo, &["--json", "@HEAD~1", "@HEAD"]);
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["left"], ".@HEAD~1");
    assert_eq!(value["summary"]["moved"], 1);
    assert_eq!(value["summary"]["equal"], 1);
    assert_eq!(value["pairs"][0]["status"], "moved");
    assert_eq!(value["pairs"][0]["left"], "src/a.txt");
    assert_eq!(value["pairs"][0]["right"], "lib/a.txt");
    assert_eq!(value["pairs"].as_array().unwrap().len(), 2);
}

#[test]
fn compare_equal_folders_exits_zero() {
    let repo = moved_repo();
    let output = anydiff(&repo, &["--print", "@HEAD", "."]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");
}

#[test]
fn compare_without_moves() {
    let repo = moved_repo();
    let output = anydiff(
        &repo,
        &[
            "--print",
            "--no-moves",
            "--color",
            "never",
            "@HEAD~1",
            "@HEAD",
        ],
    );
    assert_eq!(
        stdout(&output),
        "A     lib/a.txt\nD     src/a.txt\nM     src/b.txt\n"
    );
}

#[test]
fn compare_all_lists_equal_folders() {
    let repo = TestRepo::new();
    repo.write("keep/a.txt", "a\n")
        .write("keep/b.txt", "b\n")
        .write("x.txt", "x\n");
    repo.commit("first");
    repo.write("x.txt", "changed\n");
    repo.commit("second");
    let output = anydiff(
        &repo,
        &["--print", "--all", "--color", "never", "@HEAD~1", "@HEAD"],
    );
    assert_eq!(stdout(&output), "=     keep/ (2 files)\nM     x.txt\n");
    assert_eq!(stderr(&output), "1 modified, 2 equal\n");

    let json = anydiff(&repo, &["--all", "--json", "@HEAD~1", "@HEAD"]);
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(value["equal_folders"][0]["path"], "keep");
    assert_eq!(value["equal_folders"][0]["files"], 2);
    assert_eq!(value["summary"]["equal"], 2);
}

#[test]
fn history_text_and_json() {
    let repo = TestRepo::new();
    let body: String = (0..10).map(|i| format!("line {i}\n")).collect();
    repo.write("src/a.txt", &body);
    repo.commit("add a");
    repo.rename("src/a.txt", "lib/a.txt");
    repo.commit("move a");

    let output = anydiff(&repo, &["--history", "--color", "never", "lib/a.txt"]);
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4);
    assert!(
        lines[0].ends_with("  2026-01-01  anydiff test  move a"),
        "{text}"
    );
    assert_eq!(lines[1], "    R100  src/a.txt -> lib/a.txt");
    assert!(lines[2].ends_with("add a"));
    assert_eq!(lines[3], "    A     src/a.txt");

    let json = anydiff(&repo, &["--history", "--json", "-n", "1", "lib/a.txt"]);
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    let commit = &value["commits"][0];
    assert_eq!(commit["commit"], repo.git(&["rev-parse", "HEAD"]));
    assert_eq!(commit["date"], "2026-01-01T00:00:00+00:00");
    assert_eq!(commit["changes"][0]["status"], "moved");
    assert_eq!(commit["changes"][0]["left"], "src/a.txt");
    assert_eq!(value["commits"].as_array().unwrap().len(), 1);
    let root = std::path::PathBuf::from(value["root"].as_str().unwrap());
    assert_eq!(
        dunce::canonicalize(root).unwrap(),
        dunce::canonicalize(repo.path()).unwrap()
    );
}

#[test]
fn window_mode_reports_a_missing_side_without_opening() {
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n");
    let output = anydiff(&repo, &["a.txt", "missing.txt"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("missing.txt does not exist"));
    assert_eq!(stdout(&output), "");
}

#[test]
fn argument_errors() {
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n").write("b.txt", "b\n");
    repo.commit("a");
    // One path needs a Git repository.
    let outside = repo.path().parent().unwrap().join("outside.txt");
    fs::write(&outside, "").unwrap();
    let one = anydiff(&repo, &["--print", outside.to_str().unwrap()]);
    assert_eq!(one.status.code(), Some(2));
    assert!(stderr(&one).contains("give two files or folders"));
    let nowhere = anydiff(&repo, &["--print", "nowhere.txt"]);
    assert_eq!(nowhere.status.code(), Some(2));
    assert!(stderr(&nowhere).contains("nowhere.txt does not exist"));
    // A merge whose base is not a file on disk needs --output.
    let no_output = anydiff(&repo, &["a.txt", "a.txt@HEAD", "b.txt"]);
    assert_eq!(no_output.status.code(), Some(2));
    assert!(stderr(&no_output).contains("--output"));
    let json = anydiff(&repo, &["--json", "a.txt", "a.txt@HEAD", "b.txt"]);
    assert_eq!(json.status.code(), Some(2));
    let output_of_two = anydiff(&repo, &["--output", "x.txt", "a.txt", "b.txt"]);
    assert_eq!(output_of_two.status.code(), Some(2));
    let history = anydiff(&repo, &["--history", "a.txt", "b.txt"]);
    assert_eq!(history.status.code(), Some(2));
    let wait = anydiff(&repo, &["--wait", "--print", "a.txt", "b.txt"]);
    assert_eq!(wait.status.code(), Some(2));
    let new_window = anydiff(&repo, &["--new-window", "--json", "a.txt", "b.txt"]);
    assert_eq!(new_window.status.code(), Some(2));
    // Without files only the window can choose them.
    for args in [
        &["--print"][..],
        &["--json"],
        &["--history"],
        &["--output", "x.txt"],
    ] {
        let none = anydiff(&repo, args);
        assert_eq!(none.status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn json_for_files() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\ntwo\n")
        .write("b.txt", "one\r\nTWO\r\n");
    let output = anydiff(&repo, &["--json", "a.txt", "b.txt"]);
    assert_eq!(output.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["equal"], false);
    assert_eq!(value["binary"], false);
    assert_eq!(value["right_line_endings"], "CRLF");
    assert_eq!(value["line_endings_ignored"], true);
    assert!(value["diff"].as_str().unwrap().contains("-two\n+TWO\n"));
}

#[test]
fn history_at_the_index_starts_with_staged_changes() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\n");
    repo.commit("add a");
    repo.write("a.txt", "two\n");
    repo.git(&["add", "a.txt"]);

    let output = anydiff(&repo, &["--history", "--color", "never", "a.txt@index"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "index       staged changes");
    assert_eq!(lines[1], "    M     a.txt");
    assert!(lines[2].ends_with("add a"), "{text}");

    let json = anydiff(&repo, &["--history", "--json", "a.txt@index"]);
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    let staged = &value["commits"][0];
    assert_eq!(staged["commit"], "index");
    assert_eq!(staged["date"], serde_json::Value::Null);
    assert_eq!(staged["changes"][0]["status"], "modified");
    assert_eq!(value["commits"][1]["summary"], "add a");
}

#[test]
fn merge_print_with_and_without_conflicts() {
    let repo = TestRepo::new();
    repo.write("base.txt", "a\nb\nc\nd\n")
        .write("left.txt", "A\nb\nc\nd\n")
        .write("right.txt", "a\nb\nc\nD\n")
        .write("other.txt", "a\nB\nc\nd\n");

    let clean = anydiff(&repo, &["--print", "left.txt", "base.txt", "right.txt"]);
    assert_eq!(clean.status.code(), Some(0), "{}", stderr(&clean));
    assert_eq!(stdout(&clean), "A\nb\nc\nD\n");

    let conflict = anydiff(&repo, &["--print", "left.txt", "base.txt", "other.txt"]);
    assert_eq!(conflict.status.code(), Some(1));
    assert_eq!(
        stdout(&conflict),
        "<<<<<<< left.txt\nA\nb\n=======\na\nB\n>>>>>>> other.txt\nc\nd\n"
    );
    assert_eq!(stderr(&conflict), "1 conflict\n");

    let folder = anydiff(&repo, &["--print", ".", "base.txt", "right.txt"]);
    assert_eq!(folder.status.code(), Some(2));
}

#[test]
fn ignore_case_and_matching_lines() {
    let repo = TestRepo::new();
    repo.write("a.txt", "// built 1 May\nHello\nsame\n")
        .write("b.txt", "// built 2 May\nhello\nsame\n");
    let plain = anydiff(&repo, &["--print", "a.txt", "b.txt"]);
    assert_eq!(plain.status.code(), Some(1));
    let case = anydiff(&repo, &["--print", "-i", "a.txt", "b.txt"]);
    assert_eq!(case.status.code(), Some(1));
    let both = anydiff(
        &repo,
        &["--print", "-i", "-I", "^// built", "a.txt", "b.txt"],
    );
    assert_eq!(both.status.code(), Some(0), "{}", stderr(&both));
    let bad = anydiff(&repo, &["--print", "-I", "(", "a.txt", "b.txt"]);
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn compare_with_rules() {
    let repo = moved_repo();
    let output = anydiff(
        &repo,
        &[
            "--json",
            "--exclude",
            "same.txt",
            "--map",
            "src=lib",
            "--pair",
            "src/b.txt=missing.txt",
            "@HEAD~1",
            "@HEAD",
        ],
    );
    assert_eq!(output.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["summary"]["equal"], 1);
    assert_eq!(value["summary"]["only_left"], 1);
    assert_eq!(value["summary"]["only_right"], 1);
    assert_eq!(value["rules"]["exclude"][0], "same.txt");
    assert_eq!(value["rules"]["map"][0]["right"], "lib");
    assert_eq!(
        value["unused_rules"][0],
        "pair src/b.txt=missing.txt: missing.txt is not in the right folder"
    );
    let pairs = value["pairs"].as_array().unwrap();
    assert_eq!(pairs.len(), 2);
    // The map takes the left src/b.txt to lib/b.txt, which is not there.
    assert_eq!(pairs[0]["left"], "src/b.txt");
    assert_eq!(pairs[0]["status"], "only_left");
    assert_eq!(pairs[1]["right"], "src/b.txt");
    assert_eq!(pairs[1]["status"], "only_right");

    let all = anydiff(
        &repo,
        &["--json", "--all", "--map", "src=lib", "@HEAD~1", "@HEAD"],
    );
    let value: serde_json::Value = serde_json::from_slice(&all.stdout).unwrap();
    let mapped = value["pairs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|pair| pair["left"] == "src/a.txt")
        .unwrap();
    assert_eq!(mapped["right"], "lib/a.txt");
    assert_eq!(mapped["status"], "equal");
    assert_eq!(mapped["paired_by"], "map");

    let printed = anydiff(
        &repo,
        &["--print", "--pair", "nothing=else", "@HEAD~1", "@HEAD"],
    );
    assert!(
        stderr(&printed).contains("note: --pair nothing=else: nothing is not in the left folder")
    );
    let bad = anydiff(&repo, &["--json", "--include", "src/[", "@HEAD~1", "@HEAD"]);
    assert_eq!(bad.status.code(), Some(2));
    let files = anydiff(&repo, &["--json", "--exclude", "x", "same.txt", "same.txt"]);
    assert_eq!(files.status.code(), Some(2));
}

/// Applies the printed diff of two texts to the first one with `git apply`.
fn apply_printed(left: &str, right: &str, options: &[&str]) -> String {
    let repo = TestRepo::new();
    repo.write("old/f", left).write("new/f", right);
    let args = [&["--print"], options, &["old/f", "new/f"]].concat();
    let output = anydiff(&repo, &args);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    let patch = String::from_utf8(output.stdout).unwrap();
    let patch =
        patch
            .replacen("--- old/f", "--- a/old/f", 1)
            .replacen("+++ new/f", "+++ b/old/f", 1);
    repo.write("p.patch", &patch);
    repo.git(&["apply", "p.patch"]);
    repo.read("old/f")
}

#[test]
fn a_printed_diff_is_a_patch() {
    let crlf = |text: &str| text.replace('\n', "\r\n");
    let (left, right) = ("1\n2\n3\n4\n5\n6\n7\n8\n", "X\n2\n3\n#n\n4\n5\n6\n7\nY\n");
    assert_eq!(apply_printed(left, right, &[]), right);
    assert_eq!(apply_printed(&crlf(left), &crlf(right), &[]), crlf(right));
    // The ignored line is between two changes.
    assert_eq!(apply_printed(left, right, &["-I", "^#"]), right);
    // Line breaks that do not count stay as they are, and those that count change.
    assert_eq!(apply_printed(&crlf(left), right, &[]), crlf(right));
    assert_eq!(apply_printed(&crlf(left), right, &["--strict-eol"]), right);
    // Control characters of the text
    let (left, right) = ("a \u{1b}[1mb\u{1b}[0m\u{7}\n", "a b\u{1}\n");
    assert_eq!(apply_printed(left, right, &[]), right);
}

#[test]
fn files_with_other_undecoded_bytes_differ() {
    let repo = TestRepo::new();
    let bom = b"\xef\xbb\xbf";
    for (name, byte) in [("a", 0xe8), ("b", 0xe9), ("c", 0xe8)] {
        let bytes = [&bom[..], b"caff", &[byte], b"\n"].concat();
        fs::write(repo.path().join(name), bytes).unwrap();
    }
    let output = anydiff(&repo, &["--print", "a", "b"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("differ in bytes"));
    let json: serde_json::Value =
        serde_json::from_slice(&anydiff(&repo, &["--json", "a", "b"]).stdout).unwrap();
    assert_eq!(json["equal"], false);
    assert_eq!(
        anydiff(&repo, &["--print", "a", "c"]).status.code(),
        Some(0)
    );
    // With a difference that does not count
    for (name, byte) in [("d", 0xe8), ("e", 0xe9)] {
        let bytes = [&bom[..], b"Caff", &[byte], b"\r\n"].concat();
        fs::write(repo.path().join(name), bytes).unwrap();
    }
    for (right, code) in [("d", 0), ("e", 1)] {
        let output = anydiff(&repo, &["--print", "-i", "a", right]);
        assert_eq!(output.status.code(), Some(code), "{right}");
    }
}

#[test]
fn line_endings_that_count_are_named() {
    let repo = TestRepo::new();
    repo.write("a", "a\rb\r").write("b", "a\nb\n");
    let output = anydiff(&repo, &["--print", "--strict-eol", "a", "b"]);
    assert_eq!(output.status.code(), Some(1));
    let notes = String::from_utf8(output.stderr).unwrap();
    assert!(notes.contains("line endings differ (CR and LF)"), "{notes}");
    // The largest number of lines around a change
    let output = anydiff(
        &repo,
        &["--print", "--strict-eol", "-U", "4294967295", "a", "b"],
    );
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn setup_git_writes_the_global_configuration() {
    let repo = TestRepo::new();
    let config = repo.path().join("global config");
    fs::write(&config, "[diff]\n\ttool = other\n\ttool = vimdiff\n").unwrap();
    let program = std::path::Path::new(env!("CARGO_BIN_EXE_anydiff"));
    let run = |path: &std::path::Path| {
        let output = Command::new(program)
            .arg("--setup-git")
            .current_dir(program.parent().unwrap())
            .env("GIT_CONFIG_GLOBAL", &config)
            .env("PATH", path_with(path))
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        stdout(&output)
    };
    let get = |name: &str| {
        let output = Command::new("git")
            .args(["config", "--global", "--get-all", name])
            .env("GIT_CONFIG_GLOBAL", &config)
            .output()
            .unwrap();
        stdout(&output).trim().to_string()
    };
    // Without this program on the PATH the command has its full path. An empty entry is the
    // folder of the program here, and another folder when Git runs the command.
    let printed = run(std::path::Path::new(""));
    assert!(
        printed.contains("diff.tool = anydiff  (it was other, vimdiff)\n"),
        "{printed}"
    );
    assert_eq!(get("diff.tool"), "anydiff");
    assert_eq!(get("merge.tool"), "anydiff");
    assert_eq!(get("difftool.prompt"), "false");
    assert_eq!(get("mergetool.anydiff.trustExitCode"), "true");
    let full = program.display().to_string().replace('\\', "/");
    assert_eq!(
        get("difftool.anydiff.cmd"),
        format!("'{full}' --wait \"$LOCAL\" \"$REMOTE\"")
    );
    // With it on the PATH the command has its name.
    run(program.parent().unwrap());
    assert_eq!(
        get("mergetool.anydiff.cmd"),
        "anydiff --wait \"$LOCAL\" \"$BASE\" \"$REMOTE\" --output \"$MERGED\""
    );
    assert!(!run(program.parent().unwrap()).contains("it was"));
}

/// The `PATH` with `dir` first and without the other folders that have anydiff.
fn path_with(dir: &std::path::Path) -> std::ffi::OsString {
    let path = std::env::var_os("PATH").unwrap();
    let name = format!("anydiff{}", std::env::consts::EXE_SUFFIX);
    let others = std::env::split_paths(&path).filter(|d| !d.join(&name).exists());
    std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(others)).unwrap()
}

#[test]
fn history_of_a_link_to_a_missing_file() {
    let repo = TestRepo::new();
    let link = repo.path().join("link");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink("missing", &link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file("missing", &link);
    if made.is_err() {
        // Windows lets only some users make links.
        return;
    }
    repo.git(&["config", "core.symlinks", "true"]);
    repo.commit("add a link");
    let output = anydiff(&repo, &["--history", "link"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("add a link"),
        "{}",
        stdout(&output)
    );
    let missing = anydiff(&repo, &["--history", "missing"]);
    assert_eq!(missing.status.code(), Some(2));
    assert!(stderr(&missing).contains("missing does not exist"));
}

#[test]
fn one_path_is_compared_with_its_last_commit() {
    let repo = TestRepo::new();
    repo.write("a.txt", "1\n").write("sub/gone.txt", "gone\n");
    // Before the first commit everything is new.
    let new = anydiff(&repo, &["--print", "--color", "never", "."]);
    assert_eq!(new.status.code(), Some(1), "{}", stderr(&new));
    assert_eq!(stdout(&new), "A     a.txt\nA     sub/gone.txt\n");

    repo.commit("first");
    let equal = anydiff(&repo, &["--print", "."]);
    assert_eq!(equal.status.code(), Some(0), "{}", stderr(&equal));
    repo.write("a.txt", "2\n").write("new.txt", "new\n");
    repo.git(&["add", "a.txt"]);
    fs::remove_file(repo.path().join("sub/gone.txt")).unwrap();
    let all = anydiff(&repo, &["--print", "--color", "never", "."]);
    let listed = stdout(&all);
    let mut lines: Vec<&str> = listed.lines().collect();
    lines.sort_unstable();
    assert_eq!(
        lines,
        ["A     new.txt", "D     sub/gone.txt", "M     a.txt"]
    );
    // A file that one side does not have is empty there.
    for (file, end) in [
        ("a.txt", "-1\n+2\n"),
        ("new.txt", "+new\n"),
        ("sub/gone.txt", "-gone\n"),
    ] {
        let one = anydiff(&repo, &["--print", "--color", "never", file]);
        assert_eq!(one.status.code(), Some(1), "{}", stderr(&one));
        assert!(stdout(&one).ends_with(end), "{}", stdout(&one));
    }
    // A revision is compared with the disk: the staged text is that on disk.
    let staged = anydiff(&repo, &["--print", "a.txt@index"]);
    assert_eq!(staged.status.code(), Some(0), "{}", stdout(&staged));
    let wrong = anydiff(&repo, &["--print", "a.txt@nowhere"]);
    assert_eq!(wrong.status.code(), Some(2));
}

#[test]
fn what_a_branch_changed() {
    let repo = TestRepo::new();
    repo.write("sub/a.txt", "1\n").write("b.txt", "b\n");
    repo.commit("first");
    repo.branch("feature/x");
    repo.write("sub/a.txt", "branch\n")
        .write("sub/new.txt", "new\n");
    repo.commit("on the branch");
    repo.checkout("main");
    repo.write("b.txt", "main\n");
    repo.commit("on main");

    let list = |args: &[&str]| {
        let output = anydiff(&repo, &[&["--print", "--color", "never"], args].concat());
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        let mut lines: Vec<String> = stdout(&output)
            .lines()
            .map(|line| line.replace("     ", " "))
            .collect();
        lines.sort_unstable();
        lines
    };
    let branch = ["A sub/new.txt", "M sub/a.txt"];
    let git = repo.git(&["diff", "--name-status", "main...feature/x"]);
    let mut git: Vec<String> = git.lines().map(|line| line.replace('\t', " ")).collect();
    git.sort_unstable();
    assert_eq!(git, branch);
    assert_eq!(list(&["main...feature/x"]), branch);
    assert_eq!(list(&["@main...feature/x"]), branch);
    assert_eq!(
        list(&["main..feature/x"]),
        ["A sub/new.txt", "M b.txt", "M sub/a.txt"]
    );
    assert_eq!(list(&["@main...feature/x", "@feature/x"]), branch);
    assert_eq!(list(&["sub@main...feature/x"]), ["A new.txt", "M a.txt"]);
    // Both branches as they are
    assert_eq!(
        list(&["@main..feature/x"]),
        ["A sub/new.txt", "M b.txt", "M sub/a.txt"]
    );
    // An end that is not there is HEAD, which is main here.
    assert_eq!(list(&["feature/x..."]), ["M b.txt"]);
    // The branch added the file.
    let file = anydiff(
        &repo,
        &[
            "--print",
            "--color",
            "never",
            "sub/new.txt@main...feature/x",
        ],
    );
    assert!(stdout(&file).ends_with("+new\n"), "{}", stderr(&file));

    repo.git(&["checkout", "-q", "--orphan", "other"]);
    repo.commit("without a parent");
    let parted = anydiff(&repo, &["--print", "main...other"]);
    assert_eq!(parted.status.code(), Some(2));
    assert!(
        stderr(&parted).contains("main...other"),
        "{}",
        stderr(&parted)
    );
}

#[test]
fn one_path_that_was_deleted_or_is_a_link_or_a_submodule() {
    let lib = TestRepo::new();
    lib.write("l.txt", "l\n");
    lib.commit("library");
    let repo = TestRepo::new();
    // Paths that look like revisions
    let odd = ["app/[...slug]/page.tsx", "packages/@scope/gone.ts"];
    for path in odd {
        repo.write(path, "gone\n");
    }
    repo.write("target.txt", "text\n").write("dir/a.txt", "a\n");
    repo.git(&["config", "core.symlinks", "true"]);
    let url = lib.path().display().to_string();
    let allow = "protocol.file.allow=always";
    repo.git(&["-c", allow, "submodule", "add", "-q", &url, "lib"]);
    let links = [
        ("link", "target.txt"),
        ("folder", "dir"),
        ("broken", "nowhere"),
    ];
    let linked = links.iter().all(|(name, target)| {
        let path = repo.path().join(name);
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(target, path);
        #[cfg(windows)]
        let made = match *name {
            "folder" => std::os::windows::fs::symlink_dir(target, path),
            _ => std::os::windows::fs::symlink_file(target, path),
        };
        made.is_ok()
    });
    repo.commit("first");
    for path in odd {
        fs::remove_file(repo.path().join(path)).unwrap();
        let gone = anydiff(&repo, &["--print", "--color", "never", path]);
        assert!(stdout(&gone).ends_with("-gone\n"), "{}", stderr(&gone));
    }
    // Windows lets only some users make links.
    if linked {
        for (name, _) in links {
            let same = anydiff(&repo, &["--print", name]);
            assert_eq!(
                same.status.code(),
                Some(0),
                "{name}: {}{}",
                stdout(&same),
                stderr(&same)
            );
        }
        let path = repo.path().join("link");
        fs::remove_file(&path).unwrap();
        fs::write(&path, "a file").unwrap();
        let changed = anydiff(&repo, &["--print", "link"]);
        assert_eq!(changed.status.code(), Some(1));
    }
    // The submodule at two commits, with its files and without them, when it is an empty folder
    repo.git(&["tag", "t1"]);
    repo.git(&["rm", "-q", "--cached", "lib"]);
    repo.git(&["commit", "-q", "-m", "without lib"]);
    repo.git(&["tag", "t0"]);
    let other = "0123456789012345678901234567890123456789";
    repo.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{other},lib"),
    ]);
    repo.git(&["commit", "-q", "-m", "another commit of lib"]);
    repo.git(&["tag", "t2"]);
    let id = repo.git(&["rev-parse", "t1:lib"]);
    repo.git(&["reset", "-q", "--soft", "t1"]);
    repo.git(&["reset", "-q", "--", "lib"]);
    let added = anydiff(&repo, &["--print", "--color", "never", "lib@t0..t1"]);
    let text = stdout(&added);
    assert!(
        text.ends_with(&format!("+Subproject commit {id}\n")),
        "{text}{}",
        stderr(&added)
    );
    for initialised in [true, false] {
        if !initialised {
            repo.git(&["submodule", "deinit", "-q", "-f", "lib"]);
        }
        let same = anydiff(&repo, &["--print", "lib@t1"]);
        assert_eq!(
            same.status.code(),
            Some(0),
            "{}{}",
            stdout(&same),
            stderr(&same)
        );
        // A tag of the outer repository is not one of the submodule.
        if initialised {
            let file = anydiff(&repo, &["--print", "lib/l.txt@t1"]);
            assert_eq!(file.status.code(), Some(2), "{}", stdout(&file));
        }
        let changed = anydiff(&repo, &["--print", "--color", "never", "lib@t2"]);
        let end = format!("-Subproject commit {other}\n+Subproject commit {id}\n");
        assert!(
            stdout(&changed).ends_with(&end),
            "{}{}",
            stdout(&changed),
            stderr(&changed)
        );
    }
    // The list of a folder has the same commits.
    let list = anydiff(&repo, &["--print", "--color", "never", ".@t2"]);
    assert!(stdout(&list).contains("M     lib\n"), "{}", stdout(&list));
    let list = anydiff(&repo, &["--print", "--color", "never", ".@t1"]);
    assert!(!stdout(&list).contains(" lib\n"), "{}", stdout(&list));
    let empty = anydiff(&repo, &["--print", "lib"]);
    assert_eq!(empty.status.code(), Some(0), "{}", stderr(&empty));
}

#[test]
fn the_first_commit_of_a_shallow_clone_has_no_parent() {
    let repo = TestRepo::new();
    repo.write("a.txt", "1\n");
    repo.commit("first");
    repo.write("a.txt", "2\n");
    repo.commit("second");
    repo.write("a.txt", "3\n");
    repo.commit("third");
    let url = format!(
        "file://{}",
        repo.path().display().to_string().replace('\\', "/")
    );
    repo.git(&["clone", "-q", "--depth", "2", &url, "shallow"]);
    let id = repo.git(&["rev-parse", "--short", "HEAD~1"]);
    let sides = |rev: &str| {
        let path = repo.path().join("shallow/a.txt");
        let (left, right) = (Locator::at_rev(&path, rev), Locator::at_rev(&path, &id));
        Source::open_pair(&left, &right, true)
    };
    // The history names the parent so.
    let [left, right] = sides(&format!("{id}^")).unwrap();
    assert!(left.is_missing());
    assert_eq!(right.read().unwrap(), b"2\n");
    // A revision of the user is not an empty side.
    assert!(sides("HEAD~2").is_err());
    assert!(sides("nowhere").is_err());
}

#[test]
fn files_with_conflicts() {
    let repo = TestRepo::new();
    repo.write("sub/a.txt", "1\n").write("gone.txt", "1\n");
    repo.commit("base");
    let none = anydiff(&repo, &["--conflicts", "--print"]);
    assert_eq!((none.status.code(), stdout(&none).as_str()), (Some(0), ""));
    repo.branch("side").checkout("side");
    repo.write("sub/a.txt", "side\n").remove("gone.txt");
    repo.commit("side");
    repo.checkout("main");
    repo.write("sub/a.txt", "main\n")
        .write("gone.txt", "main\n");
    repo.commit("main");
    repo.git_fails(&["merge", "side"]);

    let printed = anydiff(&repo, &["--conflicts", "--print", "sub"]);
    assert_eq!(printed.status.code(), Some(1));
    assert_eq!(
        stdout(&printed),
        "deleted by them  gone.txt\nboth modified    sub/a.txt\n"
    );
    let json = anydiff(&repo, &["--conflicts", "--json"]);
    let value: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(value["conflicts"][1]["path"], "sub/a.txt");
    assert_eq!(value["conflicts"][1]["state"], "both modified");

    // The versions of a conflict are revisions of the file.
    let sides = ["sub/a.txt@:2", "sub/a.txt@:3"];
    let diff = anydiff(&repo, &["--print", sides[0], sides[1]]);
    assert!(stdout(&diff).contains("-main\n+side\n"));
    let missing = anydiff(&repo, &["--print", "gone.txt@:1", "gone.txt@:3"]);
    assert_eq!(missing.status.code(), Some(2));
}
