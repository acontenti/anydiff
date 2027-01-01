use std::fs;

use anydiff_core::compare::compare;
use anydiff_core::{CompareOptions, Comparison, EqualFolder, Locator, Source, Status};
use anydiff_testutil::TestRepo;

fn open(repo: &TestRepo, rel: &str, rev: Option<&str>) -> Source {
    let path = repo.path().join(rel);
    let locator = match rev {
        Some(rev) => Locator::at_rev(path, rev),
        None => Locator::disk(path),
    };
    Source::open(&locator).unwrap()
}

/// Status, left path and right path of each pair.
fn summary(comparison: &Comparison) -> Vec<(Status, String, String)> {
    comparison
        .pairs
        .iter()
        .map(|p| {
            let path = |e: &Option<anydiff_core::Entry>| {
                e.as_ref().map_or(String::new(), |e| e.path.clone())
            };
            (p.status, path(&p.left), path(&p.right))
        })
        .collect()
}

fn lines(prefix: &str, count: usize) -> String {
    (0..count).map(|i| format!("{prefix} line {i}\n")).collect()
}

fn s(status: Status, left: &str, right: &str) -> (Status, String, String) {
    (status, left.to_string(), right.to_string())
}

#[test]
fn every_status_between_revisions() {
    let repo = TestRepo::new();
    repo.write("same.txt", &lines("same", 10))
        .write("changed.txt", &lines("changed", 10))
        .write("src/moved.txt", &lines("moved", 10))
        .write("src/edited.txt", &lines("edited", 20))
        .write("deleted.txt", &lines("deleted", 10));
    repo.commit("first");

    repo.write("changed.txt", &lines("other", 10));
    repo.rename("src/moved.txt", "lib/moved.txt");
    repo.rename("src/edited.txt", "lib/edited.txt");
    repo.write("lib/edited.txt", &(lines("edited", 18) + "new line\n"));
    repo.remove("deleted.txt");
    repo.write("added.txt", &lines("added", 10));
    repo.commit("second");

    let result = compare(
        &open(&repo, "", Some("HEAD~1")),
        &open(&repo, "", Some("HEAD")),
        &CompareOptions::default(),
    )
    .unwrap();
    assert_eq!(
        summary(&result),
        [
            s(Status::OnlyRight, "", "added.txt"),
            s(Status::Modified, "changed.txt", "changed.txt"),
            s(Status::OnlyLeft, "deleted.txt", ""),
            s(Status::MovedModified, "src/edited.txt", "lib/edited.txt"),
            s(Status::Moved, "src/moved.txt", "lib/moved.txt"),
            s(Status::Equal, "same.txt", "same.txt"),
        ]
    );
    let edited = &result.pairs[3];
    assert!(edited.similarity.unwrap() >= 85, "{:?}", edited.similarity);
    assert!(!result.is_equal());
    assert!(!result.similarity_skipped);
}

#[test]
fn folders_at_different_paths_and_branches() {
    let repo = TestRepo::new();
    repo.write("src/a.txt", &lines("a", 5))
        .write("src/deep/b.txt", &lines("b", 5));
    repo.commit("src");
    repo.branch("feature");
    repo.rename("src", "lib");
    repo.commit("rename folder");

    let result = compare(
        &open(&repo, "src", Some("main")),
        &open(&repo, "lib", Some("feature")),
        &CompareOptions::default(),
    )
    .unwrap();
    assert!(result.is_equal());
    assert!(result.pairs.is_empty());
    assert_eq!(
        result.equal_folders,
        [EqualFolder {
            path: String::new(),
            files: 2
        }]
    );
    assert_eq!(result.count(Status::Equal), 2);
}

#[test]
fn equal_sub_folders_are_not_opened() {
    let repo = TestRepo::new();
    repo.write("src/a/x.txt", "x\n")
        .write("src/a/y.txt", "y\n")
        .write("src/b.txt", "b\n")
        .write("lib/c.txt", "c\n");
    repo.commit("first");
    repo.write("src/b.txt", "changed\n");
    repo.commit("second");

    let result = compare(
        &open(&repo, "", Some("HEAD~1")),
        &open(&repo, "", Some("HEAD")),
        &CompareOptions::default(),
    )
    .unwrap();
    assert_eq!(
        summary(&result),
        [s(Status::Modified, "src/b.txt", "src/b.txt")]
    );
    let folder = |path: &str, files| EqualFolder {
        path: path.to_string(),
        files,
    };
    assert_eq!(result.equal_folders, [folder("lib", 1), folder("src/a", 2)]);
    assert_eq!(result.count(Status::Equal), 3);
}

#[test]
fn file_replaced_by_folder() {
    let repo = TestRepo::new();
    repo.write("x", "file\n");
    repo.commit("file");
    repo.remove("x");
    repo.write("x/y.txt", "inside\n");
    repo.commit("folder");
    let result = compare(
        &open(&repo, "", Some("HEAD~1")),
        &open(&repo, "", Some("HEAD")),
        &CompareOptions::default(),
    )
    .unwrap();
    assert_eq!(
        summary(&result),
        [
            s(Status::OnlyLeft, "x", ""),
            s(Status::OnlyRight, "", "x/y.txt"),
        ]
    );
}

#[test]
fn equal_folder_across_repositories() {
    let one = TestRepo::new();
    one.write("shared/a.txt", "a\n").write("own.txt", "one\n");
    one.commit("one");
    let two = TestRepo::new();
    two.write("shared/a.txt", "a\n").write("own.txt", "two\n");
    two.commit("two");
    let result = compare(
        &open(&one, "", Some("HEAD")),
        &open(&two, "", Some("HEAD")),
        &CompareOptions::default(),
    )
    .unwrap();
    assert_eq!(
        summary(&result),
        [s(Status::Modified, "own.txt", "own.txt")]
    );
    assert_eq!(result.equal_folders.len(), 1);
    assert_eq!(result.equal_folders[0].path, "shared");
}

#[test]
fn tree_diff_matches_full_listing() {
    let repo = TestRepo::new();
    for i in 0..30 {
        repo.write(&format!("d{}/f{i}.txt", i % 4), &lines(&format!("f{i}"), 8));
    }
    repo.commit("first");
    repo.rename("d1/f1.txt", "d3/moved.txt");
    repo.remove("d2/f2.txt");
    repo.write("d0/f0.txt", &lines("other", 8));
    repo.write("d5/new.txt", "new\n");
    repo.commit("second");
    repo.checkout("HEAD~1");
    let base = repo.path().join("base");
    repo.git(&["worktree", "add", "-q", base.to_str().unwrap(), "HEAD"]);
    repo.checkout("main");

    let options = CompareOptions::default();
    let trees = compare(
        &open(&repo, "", Some("HEAD~1")),
        &open(&repo, "", Some("HEAD")),
        &options,
    )
    .unwrap();
    let lists = compare(
        &Source::open(&Locator::disk(&base)).unwrap(),
        &open(&repo, "", Some("HEAD")),
        &options,
    )
    .unwrap();
    let changed = |c: &Comparison| -> Vec<(Status, String, String)> {
        summary(c)
            .into_iter()
            .filter(|p| p.0 != Status::Equal)
            .collect()
    };
    assert_eq!(changed(&trees), changed(&lists));
    assert_eq!(trees.count(Status::Equal), lists.count(Status::Equal));
}

#[test]
fn folders_in_two_repositories() {
    let one = TestRepo::new();
    one.write("x/a.txt", &lines("a", 5))
        .write("x/b.txt", &lines("b", 5));
    one.commit("one");
    let two = TestRepo::new();
    two.write("y/sub/a.txt", &lines("a", 5))
        .write("y/b.txt", &lines("B", 5));
    two.commit("two");

    let result = compare(
        &open(&one, "x", Some("HEAD")),
        &open(&two, "y", None),
        &CompareOptions::default(),
    )
    .unwrap();
    assert_eq!(
        summary(&result),
        [
            s(Status::Modified, "b.txt", "b.txt"),
            s(Status::Moved, "a.txt", "sub/a.txt"),
        ]
    );
}

#[test]
fn crlf_on_disk_equals_lf_blob() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\ntwo\n").write("b.txt", "x\ny\n");
    repo.commit("lf");
    fs::write(repo.path().join("a.txt"), "one\r\ntwo\r\n").unwrap();
    repo.rename("b.txt", "c.txt");
    fs::write(repo.path().join("c.txt"), "x\r\ny\r\n").unwrap();

    let result = compare(
        &open(&repo, "", Some("HEAD")),
        &open(&repo, "", None),
        &CompareOptions::default(),
    )
    .unwrap();
    assert_eq!(
        summary(&result),
        [
            s(Status::Equal, "a.txt", "a.txt"),
            s(Status::Moved, "b.txt", "c.txt"),
        ]
    );
}

#[test]
fn crlf_only_change_between_revisions_is_equal() {
    let repo = TestRepo::new();
    repo.write("a.txt", "one\ntwo\n");
    repo.commit("lf");
    repo.write("a.txt", "one\r\ntwo\r\n");
    repo.commit("crlf");
    let result = compare(
        &open(&repo, "", Some("HEAD~1")),
        &open(&repo, "", Some("HEAD")),
        &CompareOptions::default(),
    )
    .unwrap();
    assert!(result.is_equal());
}

#[test]
fn exact_move_prefers_same_file_name() {
    let repo = TestRepo::new();
    repo.write("old/config.txt", "same content\n");
    repo.commit("first");
    repo.remove("old/config.txt");
    repo.write("new/aaa.txt", "same content\n")
        .write("new/config.txt", "same content\n");
    repo.commit("second");

    let result = compare(
        &open(&repo, "", Some("HEAD~1")),
        &open(&repo, "", Some("HEAD")),
        &CompareOptions::default(),
    )
    .unwrap();
    assert_eq!(
        summary(&result),
        [
            s(Status::OnlyRight, "", "new/aaa.txt"),
            s(Status::Moved, "old/config.txt", "new/config.txt"),
        ]
    );
}

#[test]
fn empty_files_are_not_moves() {
    let repo = TestRepo::new();
    repo.write("a/__init__.py", "");
    repo.commit("first");
    repo.remove("a/__init__.py");
    repo.write("b/__init__.py", "");
    repo.commit("second");
    let result = compare(
        &open(&repo, "", Some("HEAD~1")),
        &open(&repo, "", Some("HEAD")),
        &CompareOptions::default(),
    )
    .unwrap();
    assert_eq!(
        summary(&result),
        [
            s(Status::OnlyLeft, "a/__init__.py", ""),
            s(Status::OnlyRight, "", "b/__init__.py"),
        ]
    );
}

#[test]
fn threshold_and_disabled_moves() {
    let repo = TestRepo::new();
    repo.write("a.txt", &lines("a", 10));
    repo.commit("first");
    repo.remove("a.txt");
    repo.write("b.txt", &(lines("a", 6) + &lines("b", 4)));
    repo.commit("second");
    let (left, right) = (
        open(&repo, "", Some("HEAD~1")),
        open(&repo, "", Some("HEAD")),
    );

    let default = compare(&left, &right, &CompareOptions::default()).unwrap();
    assert_eq!(default.pairs[0].status, Status::MovedModified);

    let strict = CompareOptions {
        threshold: 90,
        ..CompareOptions::default()
    };
    assert_eq!(compare(&left, &right, &strict).unwrap().pairs.len(), 2);

    let no_moves = CompareOptions {
        detect_moves: false,
        ..CompareOptions::default()
    };
    assert_eq!(compare(&left, &right, &no_moves).unwrap().pairs.len(), 2);
}

#[test]
fn too_many_candidates_skip_similarity() {
    let repo = TestRepo::new();
    repo.write("a.txt", &lines("a", 10));
    repo.commit("first");
    repo.remove("a.txt");
    repo.write("b.txt", &(lines("a", 9) + "x\n"));
    repo.commit("second");
    let options = CompareOptions {
        max_similarity_checks: 0,
        ..CompareOptions::default()
    };
    let result = compare(
        &open(&repo, "", Some("HEAD~1")),
        &open(&repo, "", Some("HEAD")),
        &options,
    )
    .unwrap();
    assert!(result.similarity_skipped);
    assert_eq!(result.count(Status::OnlyLeft), 1);
    assert_eq!(result.count(Status::OnlyRight), 1);
}

#[test]
fn index_against_disk() {
    let repo = TestRepo::new();
    repo.write("a.txt", "a\n").write("b.txt", "b\n");
    repo.commit("first");
    repo.write("a.txt", "staged\n");
    repo.git(&["add", "a.txt"]);
    repo.write("a.txt", "unstaged\n");
    let result = compare(
        &open(&repo, "", Some("index")),
        &open(&repo, "", None),
        &CompareOptions::default(),
    )
    .unwrap();
    assert_eq!(
        summary(&result),
        [
            s(Status::Modified, "a.txt", "a.txt"),
            s(Status::Equal, "b.txt", "b.txt"),
        ]
    );
}

#[test]
fn index_against_commit_skips_equal_folders() {
    let repo = TestRepo::new();
    repo.write("keep/a.txt", "a\n")
        .write("keep/deep/b.txt", "b\n")
        .write("edit/c.txt", &lines("c", 10))
        .write("edit/same/d.txt", "d\n")
        .write("top.txt", "t\n");
    repo.commit("first");
    repo.write("edit/c.txt", &(lines("c", 10) + "more\n"))
        .write("edit/new.txt", "new\n");
    // Adding single files keeps the cache tree of the other folders.
    repo.git(&["add", "edit/c.txt", "edit/new.txt"]);

    let options = CompareOptions::default();
    let head = open(&repo, "", Some("HEAD"));
    let index = open(&repo, "", Some("index"));
    let comparison = compare(&head, &index, &options).unwrap();
    let expected = vec![
        s(Status::Modified, "edit/c.txt", "edit/c.txt"),
        s(Status::OnlyRight, "", "edit/new.txt"),
        s(Status::Equal, "top.txt", "top.txt"),
    ];
    assert_eq!(summary(&comparison), expected);
    let folder = |path: &str, files| EqualFolder {
        path: path.to_string(),
        files,
    };
    assert_eq!(
        comparison.equal_folders,
        [folder("edit/same", 1), folder("keep", 2)]
    );
    assert_eq!(comparison.count(Status::Equal), 4);

    // The other way round, and from a sub-folder.
    let reversed = compare(&index, &head, &options).unwrap();
    assert_eq!(reversed.equal_folders, comparison.equal_folders);
    assert_eq!(reversed.pairs[0].status, Status::Modified);
    assert_eq!(reversed.pairs[1].status, Status::OnlyLeft);
    let sub = compare(
        &open(&repo, "edit", Some("HEAD")),
        &open(&repo, "edit", Some("index")),
        &options,
    )
    .unwrap();
    assert_eq!(sub.equal_folders, [folder("same", 1)]);
    assert_eq!(
        summary(&sub),
        [
            s(Status::Modified, "c.txt", "c.txt"),
            s(Status::OnlyRight, "", "new.txt"),
        ]
    );
    let equal = compare(
        &open(&repo, "keep", Some("HEAD")),
        &open(&repo, "keep", Some("index")),
        &options,
    )
    .unwrap();
    assert!(equal.pairs.is_empty());
    assert_eq!(equal.equal_folders, [folder("", 2)]);
}

#[test]
fn index_without_cache_tree_is_listed_in_full() {
    let repo = TestRepo::new();
    repo.write("keep/a.txt", "a\n").write("x.txt", "x\n");
    repo.commit("first");
    // An index read from an empty tree has no cache tree, and git add does not write one.
    repo.write("x.txt", "y\n");
    repo.git(&["read-tree", "--empty"]);
    repo.git(&["add", "-A"]);
    let comparison = compare(
        &open(&repo, "", Some("HEAD")),
        &open(&repo, "", Some("index")),
        &CompareOptions::default(),
    )
    .unwrap();
    assert!(comparison.equal_folders.is_empty());
    assert_eq!(
        summary(&comparison),
        [
            s(Status::Equal, "keep/a.txt", "keep/a.txt"),
            s(Status::Modified, "x.txt", "x.txt"),
        ]
    );
}

fn rules(
    include: &[&str],
    exclude: &[&str],
    maps: &[(&str, &str)],
    pairs: &[(&str, &str)],
) -> CompareOptions {
    let list = |items: &[&str]| items.iter().map(ToString::to_string).collect();
    let two = |items: &[(&str, &str)]| {
        items
            .iter()
            .map(|(l, r)| (l.to_string(), r.to_string()))
            .collect()
    };
    CompareOptions {
        rules: anydiff_core::PathRules {
            include: list(include),
            exclude: list(exclude),
            maps: two(maps),
            pairs: two(pairs),
        },
        ..CompareOptions::default()
    }
}

#[test]
fn excluded_files_take_no_part_also_in_moves() {
    let repo = TestRepo::new();
    repo.write("a/keep.txt", "keep\n")
        .write("a/old/moved.txt", &lines("moved", 10))
        .write("a/docs/notes.md", "notes\n")
        .write("b/keep.txt", "keep\n")
        .write("b/new/moved.txt", &lines("moved", 10))
        .write("b/notes.md", "other notes\n");
    let options = rules(&[], &["old/**", "*.md"], &[], &[]);
    let result = compare(&open(&repo, "a", None), &open(&repo, "b", None), &options).unwrap();
    assert_eq!(
        summary(&result),
        [
            s(Status::Equal, "keep.txt", "keep.txt"),
            s(Status::OnlyRight, "", "new/moved.txt"),
        ]
    );
    assert_eq!(result.count(Status::Equal), 1);
    assert!(result.unused_rules.is_empty());

    let options = rules(&["*.txt"], &[], &[], &[]);
    let result = compare(&open(&repo, "a", None), &open(&repo, "b", None), &options).unwrap();
    assert_eq!(
        summary(&result),
        [
            s(Status::Equal, "keep.txt", "keep.txt"),
            s(Status::Moved, "old/moved.txt", "new/moved.txt"),
        ]
    );
}

#[test]
fn maps_and_pairs_pair_files_at_other_paths() {
    let repo = TestRepo::new();
    repo.write("a/Plugins/Sim/Sim.csproj", &lines("project", 4))
        .write("a/Plugins/Sim/Unit.cs", &lines("unit", 10))
        .write("a/Main.sln", &lines("solution", 6))
        .write("b/Sim/Sim.csproj", &(lines("project", 3) + "changed\n"))
        .write("b/Sim/Unit.cs", &lines("unit", 10))
        .write("b/Sim.sln", &lines("other", 6));
    repo.commit("first");
    let options = rules(
        &[],
        &[],
        &[("Plugins/Sim", "Sim")],
        &[("Main.sln", "Sim.sln"), ("Missing.sln", "Sim.sln")],
    );
    let result = compare(
        &open(&repo, "a", Some("HEAD")),
        &open(&repo, "b", Some("HEAD")),
        &options,
    )
    .unwrap();
    assert_eq!(
        summary(&result),
        [
            s(Status::Modified, "Main.sln", "Sim.sln"),
            s(Status::Modified, "Plugins/Sim/Sim.csproj", "Sim/Sim.csproj"),
            s(Status::Equal, "Plugins/Sim/Unit.cs", "Sim/Unit.cs"),
        ]
    );
    let by: Vec<_> = result.pairs.iter().map(|p| p.paired_by).collect();
    use anydiff_core::PairedBy;
    assert_eq!(
        by,
        [
            Some(PairedBy::Rule),
            Some(PairedBy::Map),
            Some(PairedBy::Map)
        ]
    );
    assert_eq!(
        result.unused_rules,
        ["pair Missing.sln=Sim.sln: Missing.sln is not in the left folder"]
    );

    // The whole left folder pairs with a folder of the right side, and a folder that is not there
    // gives a note.
    let maps = rules(&[], &[], &[("Plugins", "."), ("Main", "Nothing")], &[]);
    let result = compare(
        &open(&repo, "a", Some("HEAD")),
        &open(&repo, "b", Some("HEAD")),
        &maps,
    )
    .unwrap();
    let moved = result.pairs.iter().filter(|p| p.status == Status::Moved);
    assert_eq!(moved.count(), 0);
    assert_eq!(
        result.unused_rules,
        ["map Main=Nothing: no file of the left folder is under Main"]
    );
    let maps = rules(&[], &[], &[("Plugins/Sim", "Nothing")], &[]);
    let (a, b) = (open(&repo, "a", None), open(&repo, "b", None));
    assert_eq!(
        compare(&a, &b, &maps).unwrap().unused_rules,
        ["map Plugins/Sim=Nothing: no file of the right folder is under Nothing"]
    );
}

#[test]
fn a_submodule_on_disk_is_its_commit() {
    let repo = TestRepo::new();
    repo.write("x.txt", "x\n").write("m-x.txt", "x\n");
    repo.git(&["init", "-q", "m"]);
    repo.write("m/a.txt", "a\n").write("m/b/c.txt", "c\n");
    let commit = |message: &str| {
        repo.git(&["-C", "m", "add", "."]);
        let user = ["-c", "user.name=t", "-c", "user.email=t@t.invalid"];
        repo.git(&[&["-C", "m"][..], &user, &["commit", "-q", "-m", message]].concat());
    };
    commit("one");
    // git add stores the folder of a repository as a submodule.
    repo.git(&["add", "."]);
    repo.git(&["commit", "-q", "-m", "first"]);
    let changed = || -> Vec<(Status, String)> {
        ["HEAD", "index"]
            .iter()
            .map(|rev| {
                let git = Source::open(&Locator::at_rev(repo.path(), rev)).unwrap();
                let disk = Source::open(&Locator::disk(repo.path())).unwrap();
                let there = compare(&git, &disk, &CompareOptions::default()).unwrap();
                let back = compare(&disk, &git, &CompareOptions::default()).unwrap();
                assert_eq!(there.is_equal(), back.is_equal());
                let pairs = there.pairs.iter().filter(|p| p.status != Status::Equal);
                pairs
                    .map(|p| (p.status, p.path().to_string()))
                    .collect::<Vec<_>>()
            })
            .reduce(|head, index| {
                assert_eq!(head, index);
                head
            })
            .unwrap()
    };
    assert!(changed().is_empty());
    let modified = [(Status::Modified, "m".to_string())];
    // A change in its files, then another commit
    repo.write("m/a.txt", "b\n");
    assert_eq!(changed(), modified);
    commit("two");
    assert_eq!(changed(), modified);
    repo.git(&["add", "m"]);
    repo.git(&["commit", "-q", "-m", "second"]);
    assert!(changed().is_empty());
    // A submodule that is not checked out is an empty folder.
    std::fs::rename(repo.path().join("m"), repo.path().join("../away")).unwrap();
    std::fs::create_dir(repo.path().join("m")).unwrap();
    assert!(changed().is_empty());
    std::fs::remove_dir(repo.path().join("m")).unwrap();
    assert_eq!(changed(), [(Status::OnlyLeft, "m".to_string())]);
}
