use anydiff_core::{RefKind, Repository, Status};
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

#[test]
fn the_details_and_the_files_of_a_commit() {
    let repo = repo();
    repo.rename("a.txt", "c.txt");
    repo.write("new.txt", "n\n");
    let message = "Move a\n\nThe first paragraph\nhas two lines.\n\nFixes: 12\n";
    let id = repo.commit(message);
    let (found, _) = Repository::discover(&repo.path()).unwrap();
    let id = found.resolve(&id).unwrap();
    assert_eq!(found.head(), Some(id));
    let details = found.details(id).unwrap();
    assert_eq!(details.message, message.trim_end());
    assert_eq!(details.committer_name, "anydiff test");
    assert_eq!(details.committed, found.commit("HEAD").unwrap().date_time());
    let files = |rev: &str| -> Vec<(Status, String)> {
        let id = found.resolve(rev).unwrap();
        let pairs = found.changes(id).unwrap();
        pairs
            .iter()
            .map(|pair| (pair.status, pair.path().to_string()))
            .collect()
    };
    assert_eq!(
        files("HEAD"),
        [
            (Status::Moved, "c.txt".to_string()),
            (Status::OnlyRight, "new.txt".to_string())
        ]
    );
    assert_eq!(files("v1~1"), [(Status::OnlyRight, "a.txt".to_string())]);
}

#[test]
fn the_command_that_left_conflicts_and_the_names_of_its_sides() {
    let repo = TestRepo::new();
    repo.write("a.txt", "base\n").commit("base");
    repo.branch("topic").checkout("topic");
    repo.write("a.txt", "topic\n");
    let topic = repo.commit("topic");
    repo.checkout("main");
    repo.write("a.txt", "main\n").commit("main");
    let found = || {
        let (repo, _) = Repository::discover(&repo.path()).unwrap();
        let operation = repo.operation()?;
        Some((operation.name, repo.side_names(&operation)))
    };
    let names = |ours: &str, theirs: &str| [Some(ours.to_string()), Some(theirs.to_string())];
    assert_eq!(found(), None);
    repo.git_fails(&["merge", "topic"]);
    assert_eq!(found(), Some(("Merge", names("main", "topic"))));
    repo.git(&["merge", "--abort"]);
    repo.git_fails(&["cherry-pick", "topic"]);
    assert_eq!(found(), Some(("Cherry-pick", names("main", "topic"))));
    repo.git(&["cherry-pick", "--abort"]);
    // The commits of the branch that moves are theirs.
    repo.checkout("topic");
    for backend in ["--merge", "--apply"] {
        repo.git_fails(&["rebase", backend, "main"]);
        assert_eq!(found(), Some(("Rebase", names("main", "topic"))));
        repo.git(&["rebase", "--abort"]);
    }
    // A commit without a name
    repo.checkout("main");
    repo.git(&["branch", "-D", "topic"]);
    repo.git_fails(&["merge", topic.trim()]);
    assert_eq!(found(), Some(("Merge", names("main", &topic.trim()[..8]))));
}
