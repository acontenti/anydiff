use anydiff_core::{RefKind, Repository};
use anydiff_testutil::TestRepo;

/// main with three commits, a tag on the second, a feature branch with one more commit,
/// and origin/main as a remote branch at the first commit.
fn repo() -> TestRepo {
    let repo = TestRepo::new();
    repo.write("a.txt", "1\n");
    let first = repo.commit("first");
    repo.write("a.txt", "2\n");
    repo.commit("second");
    repo.git(&["tag", "v1"]);
    repo.git(&["tag", "-a", "v1-annotated", "-m", "annotated"]);
    repo.write("a.txt", "3\n");
    repo.commit("third");
    repo.branch("feature");
    repo.write("b.txt", "b\n");
    repo.commit("feature work");
    repo.checkout("main");
    repo.git(&["update-ref", "refs/remotes/origin/main", &first]);
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    repo
}

#[test]
fn finds_the_repository_of_a_path_inside_it() {
    let repo = repo();
    let (found, rel) = Repository::discover(&repo.path().join("src").join("x.rs")).unwrap();
    assert_eq!(found.root(), dunce::canonicalize(repo.path()).unwrap());
    assert_eq!(rel, "src/x.rs");
    assert_eq!(found.head_branch().as_deref(), Some("main"));
    let (_, rel) = Repository::discover(&repo.path()).unwrap();
    assert_eq!(rel, "");
}

#[test]
fn lists_branches_remote_branches_and_tags() {
    let repo = repo();
    let (found, _) = Repository::discover(&repo.path()).unwrap();
    let refs = found.references().unwrap();
    let names: Vec<(RefKind, &str, &str)> = refs
        .iter()
        .map(|r| (r.kind, r.name.as_str(), r.commit.summary.as_str()))
        .collect();
    // Branches with the same commit time are sorted by name
    assert!(names.contains(&(RefKind::Branch, "feature", "feature work")));
    assert!(names.contains(&(RefKind::Branch, "main", "third")));
    assert_eq!(names[2], (RefKind::Remote, "origin/main", "first"));
    assert_eq!(
        names[3..],
        [
            (RefKind::Tag, "v1", "second"),
            (RefKind::Tag, "v1-annotated", "second"),
        ]
    );
}

#[test]
fn lists_the_commits_of_a_revision_newest_first() {
    let repo = repo();
    let (found, _) = Repository::discover(&repo.path()).unwrap();
    let summaries = |rev: &str, skip: usize, limit: usize| -> Vec<String> {
        found
            .commits(rev, skip, limit)
            .unwrap()
            .into_iter()
            .map(|c| c.summary)
            .collect()
    };
    assert_eq!(
        summaries("feature", 0, 10),
        ["feature work", "third", "second", "first"]
    );
    assert_eq!(summaries("HEAD", 1, 1), ["second"]);
    assert_eq!(summaries("v1-annotated", 0, 10), ["second", "first"]);
    assert_eq!(found.commit("HEAD~1").unwrap().summary, "second");
    assert!(found.commits("no-such-branch", 0, 10).is_err());
}

#[test]
fn a_detached_head_has_no_branch() {
    let repo = repo();
    repo.checkout("v1");
    let (found, _) = Repository::discover(&repo.path()).unwrap();
    assert_eq!(found.head_branch(), None);
}
