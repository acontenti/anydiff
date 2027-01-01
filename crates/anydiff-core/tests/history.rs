use anydiff_core::history::history;
use anydiff_core::{CompareOptions, HistoryEntry, HistoryOptions, Locator, Source, Status};
use anydiff_testutil::TestRepo;

fn open(repo: &TestRepo, rel: &str, rev: Option<&str>) -> Source {
    let path = repo.path().join(rel);
    let locator = match rev {
        Some(rev) => Locator::at_rev(path, rev),
        None => Locator::disk(path),
    };
    Source::open(&locator).unwrap()
}

fn lines(prefix: &str, count: usize) -> String {
    (0..count).map(|i| format!("{prefix} line {i}\n")).collect()
}

/// Commit summary, path, and the status and paths of each change.
type Change = (Status, String, String);
type Summary = (String, String, Vec<Change>);

fn summary(entries: &[HistoryEntry]) -> Vec<Summary> {
    entries
        .iter()
        .map(|e| {
            let changes = e
                .changes
                .iter()
                .map(|p| {
                    let path = |x: &Option<anydiff_core::Entry>| {
                        x.as_ref().map_or(String::new(), |x| x.path.clone())
                    };
                    (p.status, path(&p.left), path(&p.right))
                })
                .collect();
            (
                e.commit
                    .as_ref()
                    .map_or("(staged)".to_string(), |c| c.summary.clone()),
                e.path.clone(),
                changes,
            )
        })
        .collect()
}

fn c(status: Status, left: &str, right: &str) -> Change {
    (status, left.to_string(), right.to_string())
}

fn e(summary: &str, path: &str, changes: Vec<Change>) -> Summary {
    (summary.to_string(), path.to_string(), changes)
}

fn file_repo() -> TestRepo {
    let repo = TestRepo::new();
    repo.write("src/lexer.c", &lines("lexer", 20))
        .write("other.txt", "o\n");
    repo.commit("add lexer");
    repo.write("other.txt", "o2\n");
    repo.commit("touch other");
    repo.write("src/lexer.c", &(lines("lexer", 20) + "more\n"));
    repo.commit("edit lexer");
    repo.rename("src/lexer.c", "lib/parser/lexer.c");
    repo.write("lib/parser/lexer.c", &(lines("lexer", 19) + "more\n"));
    repo.commit("move lexer");
    repo.write("lib/parser/lexer.c", &(lines("lexer", 19) + "more\nend\n"));
    repo.commit("edit moved lexer");
    repo
}

#[test]
fn file_history_follows_rename() {
    let repo = file_repo();
    let entries = history(
        &open(&repo, "lib/parser/lexer.c", Some("HEAD")),
        &HistoryOptions::default(),
    )
    .unwrap();
    let path = "lib/parser/lexer.c";
    let old = "src/lexer.c";
    assert_eq!(
        summary(&entries),
        [
            e(
                "edit moved lexer",
                path,
                vec![c(Status::Modified, path, path)]
            ),
            e(
                "move lexer",
                path,
                vec![c(Status::MovedModified, old, path)]
            ),
            e("edit lexer", old, vec![c(Status::Modified, old, old)]),
            e("add lexer", old, vec![c(Status::OnlyRight, "", old)]),
        ]
    );
    assert!(entries[1].changes[0].similarity.unwrap() >= 90);
}

#[test]
fn file_history_matches_git_log_follow() {
    let repo = file_repo();
    let entries = history(
        &open(&repo, "lib/parser/lexer.c", None),
        &HistoryOptions::default(),
    )
    .unwrap();
    let ours: Vec<String> = entries
        .iter()
        .map(|e| e.commit.as_ref().unwrap().id.to_string())
        .collect();
    let git = repo.git(&["log", "--follow", "--format=%H", "--", "lib/parser/lexer.c"]);
    assert_eq!(ours.join("\n"), git);
}

#[test]
fn without_follow_history_stops_at_rename() {
    let repo = file_repo();
    let options = HistoryOptions {
        follow: false,
        ..HistoryOptions::default()
    };
    let entries = history(&open(&repo, "lib/parser/lexer.c", Some("HEAD")), &options).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[1].changes[0].status, Status::OnlyRight);
}

#[test]
fn max_entries() {
    let repo = file_repo();
    let options = HistoryOptions {
        max_entries: Some(2),
        ..HistoryOptions::default()
    };
    let entries = history(&open(&repo, "lib/parser/lexer.c", Some("HEAD")), &options).unwrap();
    assert_eq!(entries.len(), 2);
}

#[test]
fn commit_info() {
    let repo = file_repo();
    let entries = history(
        &open(&repo, "lib/parser/lexer.c", Some("HEAD")),
        &HistoryOptions::default(),
    )
    .unwrap();
    let first = entries[0].commit.as_ref().unwrap();
    assert_eq!(first.author_name, "anydiff test");
    assert_eq!(first.author_email, "test@anydiff.invalid");
    assert_eq!(first.time, 1_767_225_600);
    assert_eq!(first.parents.len(), 1);
    assert_eq!(first.id.to_string(), repo.git(&["rev-parse", "HEAD"]));
}

#[test]
fn merge_follows_the_branch_that_changed_the_file() {
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n").write("b.txt", "b\n");
    repo.commit("base");
    repo.branch("feature");
    repo.write("a.txt", "a changed\n");
    repo.commit("change a on feature");
    repo.checkout("main");
    repo.write("b.txt", "b changed\n");
    repo.commit("change b on main");
    repo.git(&["merge", "-q", "--no-edit", "feature"]);

    let entries = history(
        &open(&repo, "a.txt", Some("HEAD")),
        &HistoryOptions::default(),
    )
    .unwrap();
    let summaries: Vec<&str> = entries
        .iter()
        .map(|e| e.commit.as_ref().unwrap().summary.as_str())
        .collect();
    assert_eq!(summaries, ["change a on feature", "base"]);
    let git = repo.git(&["log", "--format=%s", "--", "a.txt"]);
    assert_eq!(summaries.join("\n"), git);
}

#[test]
fn folder_history_follows_folder_rename() {
    let repo = TestRepo::new();
    repo.write("src/a.txt", &lines("a", 5))
        .write("src/b.txt", &lines("b", 5))
        .write("readme", "r\n");
    repo.commit("add src");
    repo.write("src/b.txt", &lines("B", 5));
    repo.commit("edit b");
    repo.write("readme", "r2\n");
    repo.commit("edit readme");
    repo.rename("src", "lib");
    repo.commit("rename src to lib");
    repo.write("lib/c.txt", "c\n");
    repo.remove("lib/a.txt");
    repo.commit("add c, remove a");

    let entries = history(
        &open(&repo, "lib", Some("HEAD")),
        &HistoryOptions::default(),
    )
    .unwrap();
    assert_eq!(
        summary(&entries),
        [
            e(
                "add c, remove a",
                "lib",
                vec![
                    c(Status::OnlyLeft, "lib/a.txt", ""),
                    c(Status::OnlyRight, "", "lib/c.txt"),
                ]
            ),
            e(
                "rename src to lib",
                "lib",
                vec![
                    c(Status::Moved, "src/a.txt", "lib/a.txt"),
                    c(Status::Moved, "src/b.txt", "lib/b.txt"),
                ]
            ),
            e(
                "edit b",
                "src",
                vec![c(Status::Modified, "src/b.txt", "src/b.txt")]
            ),
            e(
                "add src",
                "src",
                vec![
                    c(Status::OnlyRight, "", "src/a.txt"),
                    c(Status::OnlyRight, "", "src/b.txt"),
                ]
            ),
        ]
    );
}

#[test]
fn folder_history_without_follow() {
    let repo = TestRepo::new();
    repo.write("src/a.txt", "a\n");
    repo.commit("add src");
    repo.rename("src", "lib");
    repo.commit("rename");
    let options = HistoryOptions {
        follow: false,
        ..HistoryOptions::default()
    };
    let entries = history(&open(&repo, "lib", Some("HEAD")), &options).unwrap();
    assert_eq!(
        summary(&entries),
        [e(
            "rename",
            "lib",
            vec![c(Status::OnlyRight, "", "lib/a.txt")]
        )]
    );
}

#[test]
fn root_folder_history() {
    let repo = file_repo();
    let entries = history(&open(&repo, "", Some("HEAD")), &HistoryOptions::default()).unwrap();
    assert_eq!(entries.len(), 5);
    assert_eq!(entries[1].changes[0].status, Status::MovedModified);
}

fn staged(repo: &TestRepo, rel: &str) -> Vec<Summary> {
    summary(&history(&open(repo, rel, Some("index")), &HistoryOptions::default()).unwrap())
}

#[test]
fn index_starts_with_the_staged_change() {
    let repo = file_repo();
    repo.write("other.txt", "o3\n");
    repo.git(&["add", "other.txt"]);
    assert_eq!(
        staged(&repo, "other.txt"),
        [
            e(
                "(staged)",
                "other.txt",
                vec![c(Status::Modified, "other.txt", "other.txt")]
            ),
            e(
                "touch other",
                "other.txt",
                vec![c(Status::Modified, "other.txt", "other.txt")]
            ),
            e(
                "add lexer",
                "other.txt",
                vec![c(Status::OnlyRight, "", "other.txt")]
            ),
        ]
    );

    let entries = history(
        &open(&repo, "other.txt", Some("index")),
        &HistoryOptions {
            max_entries: Some(1),
            ..HistoryOptions::default()
        },
    )
    .unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].commit.is_none());
}

#[test]
fn index_without_staged_change_is_the_history_of_head() {
    let repo = file_repo();
    // A change on disk that is not staged.
    repo.write("other.txt", "o3\n");
    let at_index = staged(&repo, "other.txt");
    let at_head = summary(
        &history(
            &open(&repo, "other.txt", Some("HEAD")),
            &HistoryOptions::default(),
        )
        .unwrap(),
    );
    assert_eq!(at_index, at_head);
}

#[test]
fn index_follows_a_staged_rename() {
    let repo = file_repo();
    repo.rename("lib/parser/lexer.c", "lib/lexer.c");
    let entries = staged(&repo, "lib/lexer.c");
    assert_eq!(
        entries[0],
        e(
            "(staged)",
            "lib/lexer.c",
            vec![c(Status::Moved, "lib/parser/lexer.c", "lib/lexer.c")]
        )
    );
    assert_eq!(entries[1].0, "edit moved lexer");
    assert_eq!(entries[1].1, "lib/parser/lexer.c");
    assert_eq!(entries.len(), 5);

    let no_follow = history(
        &open(&repo, "lib/lexer.c", Some("index")),
        &HistoryOptions {
            follow: false,
            ..HistoryOptions::default()
        },
    )
    .unwrap();
    assert_eq!(
        summary(&no_follow),
        [e(
            "(staged)",
            "lib/lexer.c",
            vec![c(Status::OnlyRight, "", "lib/lexer.c")]
        )]
    );
}

#[test]
fn index_with_a_new_file() {
    let repo = file_repo();
    repo.write("new.txt", "new\n");
    repo.git(&["add", "new.txt"]);
    assert_eq!(
        staged(&repo, "new.txt"),
        [e(
            "(staged)",
            "new.txt",
            vec![c(Status::OnlyRight, "", "new.txt")]
        )]
    );
}

#[test]
fn index_follows_a_staged_folder_rename() {
    let repo = TestRepo::new();
    repo.write("src/a.txt", &lines("a", 10))
        .write("src/b.txt", &lines("b", 10));
    repo.commit("add src");
    repo.rename("src", "lib");
    repo.write("lib/b.txt", &(lines("b", 10) + "more\n"));
    repo.git(&["add", "-A"]);
    assert_eq!(
        staged(&repo, "lib"),
        [
            e(
                "(staged)",
                "lib",
                vec![
                    c(Status::Moved, "src/a.txt", "lib/a.txt"),
                    // As in the history of commits: same path inside the moved folder.
                    c(Status::Modified, "src/b.txt", "lib/b.txt"),
                ]
            ),
            e(
                "add src",
                "src",
                vec![
                    c(Status::OnlyRight, "", "src/a.txt"),
                    c(Status::OnlyRight, "", "src/b.txt"),
                ]
            ),
        ]
    );
}

#[test]
fn index_in_a_repository_without_commits() {
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n");
    repo.git(&["add", "a.txt"]);
    assert_eq!(
        staged(&repo, "a.txt"),
        [e(
            "(staged)",
            "a.txt",
            vec![c(Status::OnlyRight, "", "a.txt")]
        )]
    );
}

#[test]
fn a_shallow_clone_starts_at_its_oldest_commit() {
    let repo = TestRepo::new();
    for i in 0..4 {
        repo.write("a.txt", &format!("{i}\n"));
        repo.commit(&format!("c{i}"));
    }
    let url = format!(
        "file://{}",
        repo.path().display().to_string().replace('\\', "/")
    );
    repo.git(&["clone", "-q", "--depth", "2", &url, "clone"]);
    let clone = repo.path().join("clone");
    let source = Source::open(&Locator::disk(clone.join("a.txt"))).unwrap();
    let entries = history(&source, &HistoryOptions::default()).unwrap();
    assert_eq!(
        summary(&entries),
        [
            e("c3", "a.txt", vec![c(Status::Modified, "a.txt", "a.txt")]),
            e("c2", "a.txt", vec![c(Status::OnlyRight, "", "a.txt")]),
        ]
    );
    assert!(entries[1].commit.as_ref().unwrap().parents.is_empty());
    let commits = anydiff_core::Repository::discover(&clone).unwrap().0;
    assert_eq!(commits.commits("HEAD", 0, 10).unwrap().len(), 2);
}

#[test]
fn a_path_under_a_former_submodule() {
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n");
    let id = repo.commit("first");
    repo.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{id},lib"),
    ]);
    repo.git(&["commit", "-q", "-m", "submodule"]);
    repo.git(&["rm", "-q", "--cached", "lib"]);
    repo.write("lib/s.txt", "text\n");
    repo.commit("files");
    let entries = history(&open(&repo, "lib/s.txt", None), &HistoryOptions::default()).unwrap();
    assert_eq!(
        summary(&entries),
        [e(
            "files",
            "lib/s.txt",
            vec![c(Status::OnlyRight, "", "lib/s.txt")]
        )]
    );
    let old = Locator::at_rev(repo.path().join("lib/s.txt"), "HEAD~1");
    assert!(matches!(
        Source::open(&old),
        Err(anydiff_core::Error::NotFound(_))
    ));
}

#[test]
fn the_old_path_of_a_folder_is_that_of_the_parent() {
    let repo = TestRepo::new();
    for name in ["1.txt", "2.txt", "3.txt"] {
        repo.write(&format!("lib/{name}"), &lines(name, 8));
    }
    repo.commit("add lib");
    repo.branch("side").checkout("side");
    repo.write("lib/1.txt", &(lines("1.txt", 8) + "side\n"));
    repo.commit("edit on side");
    repo.checkout("main");
    repo.rename("lib", "src");
    repo.commit("rename");
    repo.git(&["merge", "-q", "--no-edit", "side"]);
    let entries = history(&open(&repo, "src", None), &HistoryOptions::default()).unwrap();
    let paths: Vec<_> = entries
        .iter()
        .map(|entry| {
            let commit = entry.commit.as_ref().unwrap();
            let name = commit.summary.split(' ').next().unwrap().to_string();
            (name, entry.path.as_str(), entry.old_path.as_deref())
        })
        .collect();
    for expected in [
        ("Merge".to_string(), "src", Some("src")),
        ("rename".to_string(), "src", Some("lib")),
        ("edit".to_string(), "lib", Some("lib")),
        ("add".to_string(), "lib", None),
    ] {
        assert!(paths.contains(&expected), "{expected:?} in {paths:?}");
    }
}

#[test]
fn a_date_that_cannot_be_read_does_not_stop_the_history() {
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n");
    repo.commit("first");
    let tree = repo.git(&["rev-parse", "HEAD^{tree}"]);
    let parent = repo.git(&["rev-parse", "HEAD"]);
    repo.write("a.txt", "b\n");
    repo.commit("second");
    let changed = repo.git(&["rev-parse", "HEAD^{tree}"]);
    assert_ne!(tree, changed);
    let who = "x <x@x.invalid>";
    repo.write(
        "commit",
        &format!(
            "tree {}\nparent {}\nauthor {who} never\ncommitter {who} 1700000000 +0000\n\nodd\n",
            changed.trim(),
            parent.trim()
        ),
    );
    let odd = repo.git(&["hash-object", "-t", "commit", "-w", "--literally", "commit"]);
    let source = open(&repo, "a.txt", Some(odd.trim()));
    let entries = history(&source, &HistoryOptions::default()).unwrap();
    assert_eq!(entries.len(), 2);
    let commit = entries[0].commit.as_ref().unwrap();
    assert_eq!(commit.author_email, "x@x.invalid");
    assert_eq!(commit.summary, "odd");
    // The list of the commits has them too, and a good author date stays.
    let repository = anydiff_core::Repository::discover(&repo.path()).unwrap().0;
    let commits = repository.commits(odd.trim(), 0, 10).unwrap();
    let summaries: Vec<&str> = commits.iter().map(|c| c.summary.as_str()).collect();
    assert_eq!(summaries, ["odd", "first"]);
    let rest = repository.commits(odd.trim(), 1, 10).unwrap();
    assert_eq!(rest.len(), 1);
    let text = repo.read("commit");
    let text = text.replace("never", "1700000000 +0100");
    repo.write(
        "commit",
        &text.replace("committer x <x@x.invalid> 1700000000", "committer x never"),
    );
    let odd = repo.git(&["hash-object", "-t", "commit", "-w", "--literally", "commit"]);
    let commit = repository.commit(odd.trim()).unwrap();
    assert_eq!((commit.time, commit.offset), (1_700_000_000, 3600));
}

#[test]
fn changes_that_are_not_staged() {
    let repo = TestRepo::new();
    repo.write("src/a.txt", "1\n").write("src/b.txt", "1\n");
    repo.commit("first");
    let changes = |rel: &str| -> Vec<(Status, String)> {
        let source = open(&repo, rel, None);
        anydiff_core::history::unstaged_changes(&source, &CompareOptions::default())
            .unwrap()
            .iter()
            .map(|pair| (pair.status, pair.path().to_string()))
            .collect()
    };
    assert!(changes("src/a.txt").is_empty() && changes("src").is_empty());
    // A staged change is not one of them.
    repo.write("src/a.txt", "2\n");
    repo.git(&["add", "src/a.txt"]);
    assert!(changes("src/a.txt").is_empty() && changes("").is_empty());
    repo.write("src/a.txt", "3\n").write("src/new.txt", "n\n");
    let modified = || (Status::Modified, "src/a.txt".to_string());
    let new = || (Status::OnlyRight, "src/new.txt".to_string());
    assert_eq!(changes("src/a.txt"), [modified()]);
    assert_eq!(changes("src/new.txt"), [new()]);
    assert_eq!(changes("src"), [modified(), new()]);
    // Line breaks alone are not a change, as in a comparison of folders.
    repo.write("src/b.txt", "1\r\n");
    assert!(changes("src/b.txt").is_empty());
    // A folder that Git does not track
    repo.write("other/x.txt", "x\n");
    assert_eq!(
        changes("other"),
        [(Status::OnlyRight, "other/x.txt".to_string())]
    );
}

#[test]
fn a_partial_clone_says_what_is_missing() {
    let repo = TestRepo::new();
    for i in 0..3 {
        repo.write("a.txt", &format!("{}{i}\n", lines("a", 10)));
        repo.commit(&format!("change {i}"));
    }
    repo.rename("a.txt", "b.txt");
    repo.write("b.txt", &format!("{}more\n", lines("a", 10)));
    repo.commit("rename");
    repo.git(&["config", "uploadpack.allowFilter", "true"]);
    let url = format!("file://{}", repo.path().display()).replace('\\', "/");
    let clone = |filter: &str, name: &str| {
        let filter = format!("--filter={filter}");
        repo.git(&["clone", "-q", "--no-local", &filter, &url, name]);
        Source::open(&Locator::disk(repo.path().join(name).join("b.txt"))).unwrap()
    };
    let options = HistoryOptions::default();
    // Without the old files the rename is not found, and the entry says so.
    let source = clone("blob:none", "../blobless");
    let entries = history(&source, &options).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].missing_content);
    assert!(!history(&open(&repo, "b.txt", None), &options).unwrap()[0].missing_content);
    // Folders of commits that are missing stop it, with the command that gets them.
    let error = history(&clone("tree:0", "../treeless"), &options).unwrap_err();
    assert!(matches!(error, anydiff_core::Error::Missing(_)), "{error}");
    assert!(error.to_string().contains("--refetch --no-filter"));
    repo.git(&[
        "-C",
        "../blobless",
        "fetch",
        "-q",
        "--refetch",
        "--no-filter",
    ]);
    assert_eq!(history(&source, &options).unwrap().len(), 4);
}
