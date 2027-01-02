use anydiff_core::history::blame;
use anydiff_core::{Locator, Source};
use anydiff_testutil::TestRepo;

/// The first line of the message of the commit of each line, or a dash.
fn summaries(source: &Source, text: &str) -> Vec<String> {
    let blame = blame(source, text, &|| true).unwrap();
    blame
        .lines
        .iter()
        .map(|line| match line {
            Some(index) => blame.commits[*index as usize].commit.summary.clone(),
            None => "-".to_string(),
        })
        .collect()
}

/// What `git blame` says of a file at a revision.
fn git_summaries(repo: &TestRepo, rev: &str, path: &str) -> Vec<String> {
    repo.git(&["blame", "--line-porcelain", rev, "--", path])
        .lines()
        .filter_map(|line| line.strip_prefix("summary "))
        .map(str::to_string)
        .collect()
}

fn numbered(name: &str, lines: std::ops::Range<usize>) -> String {
    lines.map(|i| format!("{name} line {i}\n")).collect()
}

#[test]
fn lines_come_from_the_commit_that_wrote_them() {
    let repo = TestRepo::new();
    let first = numbered("first", 0..20);
    repo.write("a.txt", &first).commit("first");
    let second = first
        .replace("first line 4\n", "second line 4\n")
        .replace("first line 9\n", "")
        + "second end\n";
    repo.write("a.txt", &second).commit("second");
    repo.write("other.txt", "other\n").commit("other file");
    // The file moves, and one of its lines changes.
    repo.rename("a.txt", "sub/b.txt");
    let third = second.replace("first line 12\n", "third line 12\n");
    repo.write("sub/b.txt", &third).commit("third");

    let source = Source::open(&Locator::at_rev(repo.path().join("sub/b.txt"), "HEAD")).unwrap();
    let found = summaries(&source, &third);
    assert_eq!(found, git_summaries(&repo, "HEAD", "sub/b.txt"));
    assert_eq!(found[4], "second");
    assert_eq!(found[11], "third");
    assert_eq!(found[19], "second");
    let blamed = blame(&source, &third, &|| true).unwrap();
    assert_eq!(blamed.commits[0].path, "sub/b.txt");
    assert_eq!(blamed.commits[0].old_path.as_deref(), Some("a.txt"));
    let oldest = blamed.commits.last().unwrap();
    assert_eq!((oldest.path.as_str(), &oldest.old_path), ("a.txt", &None));

    // Lines that are in no commit, on disk and typed in the window
    let edited = third.replace("first line 2\n", "new\nfirst line 2\n");
    repo.write("sub/b.txt", &edited);
    let source = Source::open(&Locator::disk(repo.path().join("sub/b.txt"))).unwrap();
    let found = summaries(&source, &edited);
    assert_eq!(found[2], "-");
    assert_eq!(found[3], "first");
    // Another line ending alone is no change.
    let found = summaries(&source, &edited.replace('\n', "\r\n"));
    assert_eq!(found.iter().filter(|line| *line == "-").count(), 1);
}

#[test]
fn a_merge_passes_the_lines_to_each_parent() {
    let repo = TestRepo::new();
    let base = numbered("base", 0..30);
    repo.write("a.txt", &base).commit("base");
    repo.branch("side").checkout("side");
    let side = base.replace("base line 3\n", "side line 3\n");
    repo.write("a.txt", &side).commit("side");
    repo.checkout("main");
    let main = base.replace("base line 20\n", "main line 20\nmain line 21\n");
    repo.write("a.txt", &main).commit("main");
    repo.git(&["merge", "--no-commit", "side"]);
    let merged = main
        .replace("base line 3\n", "side line 3\n")
        .replace("base line 10\n", "merge line 10\n");
    repo.write("a.txt", &merged).commit("merge");

    let source = Source::open(&Locator::at_rev(repo.path().join("a.txt"), "HEAD")).unwrap();
    let found = summaries(&source, &merged);
    assert_eq!(found, git_summaries(&repo, "HEAD", "a.txt"));
    for (line, commit) in [(3, "side"), (10, "merge"), (20, "main"), (21, "main")] {
        assert_eq!(found[line], commit);
    }
    assert_eq!(found[0], "base");
}

#[test]
fn files_without_a_commit_have_no_blame() {
    let repo = TestRepo::new();
    repo.write("new.txt", "a\nb\n");
    let source = Source::open(&Locator::disk(repo.path().join("new.txt"))).unwrap();
    // Before the first commit, and then for a file that Git does not track
    assert_eq!(summaries(&source, "a\nb\n"), ["-", "-"]);
    repo.write("other.txt", "a\n");
    repo.git(&["add", "other.txt"]);
    repo.git(&["commit", "-q", "-m", "other"]);
    assert_eq!(summaries(&source, "a\nb\n"), ["-", "-"]);
    assert!(summaries(&source, "").is_empty());

    repo.write("new.txt", "a\n").commit("one");
    repo.write("new.txt", "b\n").commit("two");
    assert!(blame(&source, "b\n", &|| false).is_err());
}

#[test]
fn a_renamed_file_has_its_blame_before_the_commit() {
    let repo = TestRepo::new();
    let text = numbered("first", 0..10);
    repo.write("a.txt", &text).commit("first");
    repo.write("other.txt", "x\n").commit("second");
    let disk = || Source::open(&Locator::disk(repo.path().join("b.txt"))).unwrap();
    // Renamed on disk only, and then also in the index
    std::fs::rename(repo.path().join("a.txt"), repo.path().join("b.txt")).unwrap();
    assert_eq!(summaries(&disk(), &text), vec!["first"; 10]);
    repo.git(&["add", "-A"]);
    assert_eq!(summaries(&disk(), &text), vec!["first"; 10]);
    let index = Source::open(&Locator::at_rev(repo.path().join("b.txt"), "index")).unwrap();
    assert_eq!(summaries(&index, &text), vec!["first"; 10]);
}

#[test]
fn a_merge_that_is_not_committed_has_the_lines_of_both_sides() {
    let repo = TestRepo::new();
    let base = numbered("base", 0..20);
    repo.write("a.txt", &base).commit("base");
    repo.branch("side").checkout("side");
    let side = base
        .replace("base line 3\n", "side line 3\n")
        .replace("base line 15\n", "side line 15\n");
    repo.write("a.txt", &side).commit("side");
    repo.checkout("main");
    repo.write("a.txt", &base.replace("base line 15\n", "main line 15\n"))
        .commit("main");
    repo.git_fails(&["merge", "side"]);
    let text = repo.read("a.txt");
    let path = repo.path().join("a.txt");
    let found = summaries(&Source::open(&Locator::disk(&path)).unwrap(), &text);
    for (line, text) in text.lines().enumerate() {
        let expected = match text.split(' ').next().unwrap() {
            name @ ("base" | "side" | "main") => name,
            _ => "-",
        };
        assert_eq!(found[line], expected, "{text}");
    }
    // The versions of the conflict
    for (rev, commit) in [(":1", "base"), (":2", "main"), (":3", "side")] {
        let source = Source::open(&Locator::at_rev(&path, rev)).unwrap();
        let text = String::from_utf8(source.read().unwrap()).unwrap();
        let found = summaries(&source, &text);
        assert_eq!(found[15], commit, "{rev}");
        assert_eq!(found[0], "base");
    }
}

#[test]
fn a_merge_has_the_lines_of_a_file_that_one_side_renamed() {
    let repo = TestRepo::new();
    let base = numbered("base", 0..20);
    repo.write("old.txt", &base).commit("base");
    repo.branch("side").checkout("side");
    let side = base.replace("base line 3\n", "side line 3\n");
    repo.write("old.txt", &side).commit("side");
    repo.checkout("main");
    repo.rename("old.txt", "new.txt");
    repo.commit("main");
    repo.git(&["merge", "--no-commit", "side"]);
    let source = Source::open(&Locator::disk(repo.path().join("new.txt"))).unwrap();
    let found = summaries(&source, &side);
    assert_eq!(found[3], "side");
    assert_eq!(found.iter().filter(|line| *line == "base").count(), 19);
}
