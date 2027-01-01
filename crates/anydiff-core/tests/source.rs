use std::fs;

use anydiff_core::{Content, Error, Locator, NodeKind, Source};
use anydiff_testutil::TestRepo;

fn open(repo: &TestRepo, rel: &str, rev: Option<&str>) -> anydiff_core::Result<Source> {
    let path = repo.path().join(rel);
    let locator = match rev {
        Some(rev) => Locator::at_rev(path, rev),
        None => Locator::disk(path),
    };
    Source::open(&locator)
}

fn read(repo: &TestRepo, rel: &str, rev: Option<&str>) -> String {
    String::from_utf8(open(repo, rel, rev).unwrap().read().unwrap()).unwrap()
}

fn paths(source: &Source) -> Vec<String> {
    source.list().unwrap().into_iter().map(|e| e.path).collect()
}

#[test]
fn a_tag_with_two_at_signs() {
    let repo = TestRepo::new();
    repo.write("src/a.txt", "tagged\n")
        .write("we@@ird/a.txt", "1\n");
    repo.commit("first");
    for tag in ["a@@b", "@scope@@x@1.0", "a@@b@@c"] {
        repo.git(&["tag", tag]);
    }
    repo.write("src/a.txt", "now\n");
    repo.remove("we@@ird/a.txt");
    repo.commit("second");
    for tag in ["a@@b", "@scope@@x@1.0", "a@@b@@c"] {
        // The second file is not on disk, and its folder has an `@@` in its name.
        for (file, text) in [("src/a.txt", "tagged\n"), ("we@@ird/a.txt", "1\n")] {
            let locator = Locator::at_rev(repo.path().join(file), tag);
            assert_eq!(Locator::parse(&locator.to_string()), locator, "{locator}");
            let source = Source::open(&locator).unwrap();
            assert_eq!(source.read().unwrap(), text.as_bytes());
        }
    }
}

#[test]
fn a_deleted_path_with_two_at_signs() {
    let repo = TestRepo::new();
    repo.write("src/a.txt", "1\n")
        .write("src@@old/a.txt", "old\n");
    repo.commit("first");
    repo.git(&["tag", "v1"]);
    repo.remove("src@@old/a.txt");
    repo.commit("second");
    // `src` is on disk, and `old/a.txt@@v1` is no revision.
    let locator = Locator::at_rev(repo.path().join("src@@old/a.txt"), "v1");
    assert_eq!(Locator::parse(&locator.to_string()), locator);
    assert_eq!(Source::open(&locator).unwrap().read().unwrap(), b"old\n");
    assert_eq!(
        Locator::parse("zz@@old/a.txt@@{-1}"),
        Locator::at_rev("zz@@old/a.txt", "@{-1}")
    );
}

/// main: a.txt v1, src/b.txt. Then a.txt v2.
/// feature: src/b.txt moved to lib/b.txt and changed. Working tree on main has a.txt v3.
fn sample_repo() -> TestRepo {
    let repo = TestRepo::new();
    repo.write("a.txt", "v1\n").write("src/b.txt", "b\n");
    repo.commit("first");
    repo.write("a.txt", "v2\n");
    repo.commit("second");
    repo.branch("feature");
    repo.rename("src/b.txt", "lib/b.txt");
    repo.write("lib/b.txt", "b changed\n");
    repo.commit("move b");
    repo.checkout("main");
    repo.write("a.txt", "v3\n");
    repo
}

#[test]
fn reads_file_at_revisions() {
    let repo = sample_repo();
    assert_eq!(read(&repo, "a.txt", None), "v3\n");
    assert_eq!(read(&repo, "a.txt", Some("HEAD")), "v2\n");
    assert_eq!(read(&repo, "a.txt", Some("HEAD~1")), "v1\n");
    assert_eq!(read(&repo, "lib/b.txt", Some("feature")), "b changed\n");
}

#[test]
fn reads_file_deleted_from_disk() {
    let repo = sample_repo();
    repo.checkout("feature");
    assert!(!repo.path().join("src/b.txt").exists());
    assert_eq!(read(&repo, "src/b.txt", Some("main")), "b\n");
}

#[test]
fn reads_staged_version() {
    let repo = sample_repo();
    repo.git(&["add", "a.txt"]);
    repo.write("a.txt", "v4\n");
    assert_eq!(read(&repo, "a.txt", Some("index")), "v3\n");
    assert_eq!(read(&repo, "a.txt", Some("HEAD")), "v2\n");
    assert_eq!(read(&repo, "a.txt", None), "v4\n");
}

#[test]
fn parsed_locator_with_rev() {
    let repo = sample_repo();
    let text = format!("{}@HEAD~1", repo.path().join("a.txt").display());
    let source = Source::open(&Locator::parse(&text)).unwrap();
    assert_eq!(source.read().unwrap(), b"v1\n");
    assert_eq!(
        source.commit_id().unwrap().to_string(),
        repo.git(&["rev-parse", "HEAD~1"])
    );
}

#[test]
fn lists_folder_at_revisions() {
    let repo = sample_repo();
    let main = open(&repo, "", Some("main")).unwrap();
    assert_eq!(main.kind(), NodeKind::Dir);
    assert_eq!(paths(&main), ["a.txt", "src/b.txt"]);

    let feature = open(&repo, "", Some("feature")).unwrap();
    assert_eq!(paths(&feature), ["a.txt", "lib/b.txt"]);

    let sub = open(&repo, "src", Some("main")).unwrap();
    assert_eq!(paths(&sub), ["b.txt"]);
    let entry = &sub.list().unwrap()[0];
    assert_eq!(
        entry.id.unwrap().to_string(),
        repo.git(&["rev-parse", "main:src/b.txt"])
    );
}

#[test]
fn lists_index_folder() {
    let repo = sample_repo();
    repo.write("src/new.txt", "new\n");
    repo.git(&["add", "src/new.txt"]);
    let index = open(&repo, "src", Some("index")).unwrap();
    assert_eq!(index.kind(), NodeKind::Dir);
    assert_eq!(paths(&index), ["b.txt", "new.txt"]);
    assert_eq!(
        paths(&open(&repo, "", Some("index")).unwrap()),
        ["a.txt", "src/b.txt", "src/new.txt"]
    );
}

#[test]
fn lists_disk_folder_with_gitignore() {
    let repo = sample_repo();
    repo.write(".gitignore", "build/\n");
    repo.write("build/out.o", "x");
    repo.write(".hidden/c.txt", "c\n");
    let disk = open(&repo, "", None).unwrap();
    assert_eq!(
        paths(&disk),
        [".gitignore", ".hidden/c.txt", "a.txt", "src/b.txt"]
    );
    assert!(disk.list().unwrap().iter().all(|e| e.id.is_none()));
}

#[test]
fn only_disk_is_writable() {
    let repo = sample_repo();
    assert!(open(&repo, "a.txt", None).unwrap().is_writable());
    assert!(open(&repo, "", None).unwrap().is_writable());
    assert!(!open(&repo, "a.txt", Some("HEAD")).unwrap().is_writable());
    assert!(!open(&repo, "a.txt", Some("index")).unwrap().is_writable());

    let path = repo.path().join("a.txt");
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions.clone()).unwrap();
    assert!(!open(&repo, "a.txt", None).unwrap().is_writable());
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&path, permissions).unwrap();
}

#[test]
fn compares_paths_in_two_repositories() {
    let one = sample_repo();
    let two = TestRepo::new();
    two.write("x/a.txt", "other\n");
    two.commit("other");
    assert_eq!(read(&one, "a.txt", Some("main")), "v2\n");
    assert_eq!(read(&two, "x/a.txt", Some("main")), "other\n");
}

#[test]
fn errors() {
    let repo = sample_repo();
    assert!(matches!(
        open(&repo, "nope.txt", None),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        open(&repo, "nope.txt", Some("HEAD")),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        open(&repo, "nope.txt", Some("index")),
        Err(Error::NotFound(_))
    ));
    assert!(matches!(
        open(&repo, "a.txt", Some("no-such-branch")),
        Err(Error::BadRevision { .. })
    ));
    assert!(matches!(
        open(&repo, "src", Some("HEAD")).unwrap().read(),
        Err(Error::IsDir(_))
    ));
    assert!(matches!(
        open(&repo, "a.txt", Some("HEAD")).unwrap().list(),
        Err(Error::NotDir(_))
    ));

    let outside = tempfile_dir();
    assert!(matches!(
        Source::open(&Locator::at_rev(outside.join("f.txt"), "HEAD")),
        Err(Error::NoRepository(_))
    ));
    fs::remove_dir_all(outside).unwrap();
}

#[test]
fn decodes_content_from_git() {
    let repo = TestRepo::new();
    repo.write("crlf.txt", "a\r\nb\r\n");
    fs::write(repo.path().join("bin.dat"), b"\x00\x01\x02").unwrap();
    repo.commit("files");
    let text = open(&repo, "crlf.txt", Some("HEAD"))
        .unwrap()
        .read_content()
        .unwrap();
    assert!(matches!(
        text,
        Content::Text { ref text, format, lossless: true }
            if text == "a\r\nb\r\n" && format.line_ending == anydiff_core::LineEnding::CrLf
    ));
    let bin = open(&repo, "bin.dat", Some("HEAD"))
        .unwrap()
        .read_content()
        .unwrap();
    assert!(matches!(bin, Content::Binary(_)));
}

fn tempfile_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("anydiff-norepo-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_path_in_git_is_the_one_that_is_written() {
    let repo = TestRepo::new();
    repo.write("readme.md", "one\n").write("Src/a.txt", "a\n");
    repo.commit("first");
    repo.git(&["mv", "readme.md", "README.md"]);
    repo.git(&["mv", "Src", "tmp"]);
    repo.git(&["mv", "tmp", "src"]);
    repo.commit("second");
    let read = |rel: &str, rev: &str| {
        let locator = Locator::at_rev(repo.path().join(rel), rev);
        Source::open(&locator).and_then(|source| source.read())
    };
    assert_eq!(read("readme.md", "HEAD~1").unwrap(), b"one\n");
    assert_eq!(read("README.md", "HEAD").unwrap(), b"one\n");
    assert_eq!(read("Src/a.txt", "HEAD~1").unwrap(), b"a\n");
    assert_eq!(read("src/a.txt", "index").unwrap(), b"a\n");
    // Where the disk ignores the letter case, a path in the wrong case finds the file of now.
    if repo.path().join("readme.MD").exists() {
        assert_eq!(read("readme.MD", "HEAD").unwrap(), b"one\n");
    }
}

#[test]
fn a_link_in_git_is_the_path_it_points_to() {
    let repo = TestRepo::new();
    repo.write("t.txt", "t\n").write("u.txt", "u\n");
    // Links from Git, also where the system does not let this test make one.
    let link = |target: &str| {
        repo.write("target", target);
        let id = repo.git(&["hash-object", "-w", "target"]);
        let info = format!("120000,{},l.txt", id.trim());
        repo.git(&["update-index", "--add", "--cacheinfo", &info]);
        std::fs::remove_file(repo.path().join("target")).unwrap();
    };
    repo.git(&["add", "t.txt", "u.txt"]);
    link("t.txt");
    repo.git(&["commit", "-q", "-m", "first"]);
    link("u.txt");
    repo.git(&["commit", "-q", "-m", "second"]);
    repo.git(&["-c", "core.symlinks=true", "checkout", "-q", "--", "l.txt"]);
    for (rev, target) in [("HEAD", "u.txt"), ("HEAD~1", "t.txt"), ("index", "u.txt")] {
        let locator = Locator::at_rev(repo.path().join("l.txt"), rev);
        let source = Source::open(&locator).unwrap();
        assert_eq!(source.read().unwrap(), target.as_bytes(), "{rev}");
    }
}

#[test]
fn a_tracked_file_is_listed_although_it_is_ignored() {
    let repo = TestRepo::new();
    repo.write(".gitignore", "*.log\ndist/\n")
        .write("keep.log", "kept\n")
        .write("other.log", "ignored\n")
        .write("dist/out.js", "built\n");
    repo.git(&["add", "-f", ".gitignore", "keep.log"]);
    repo.git(&["commit", "-q", "-m", "first"]);
    let disk = open(&repo, "", None).unwrap();
    assert_eq!(paths(&disk), [".gitignore", "keep.log"]);
    let options = anydiff_core::CompareOptions::default();
    let head = open(&repo, "", Some("HEAD")).unwrap();
    let result = anydiff_core::compare::compare(&head, &disk, &options).unwrap();
    assert!(result.is_equal());
    // A folder that Git ignores can be compared on its own.
    assert_eq!(paths(&open(&repo, "dist", None).unwrap()), ["out.js"]);
}

#[test]
fn the_index_has_a_file_with_a_conflict() {
    let repo = TestRepo::new();
    repo.write("f.txt", "base\n").write("g.txt", "g\n");
    repo.write("h.txt", "base\n");
    repo.commit("base");
    repo.branch("other").checkout("other");
    repo.write("f.txt", "theirs\n").write("h.txt", "theirs\n");
    repo.commit("theirs");
    repo.checkout("main");
    repo.write("f.txt", "ours\n").remove("h.txt");
    repo.commit("ours");
    let merge = std::process::Command::new("git")
        .args(["merge", "-q", "other"])
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert!(!merge.status.success());
    let index = open(&repo, "", Some("index")).unwrap();
    // The current branch deleted h.txt, which the other one changed.
    assert_eq!(paths(&index), ["f.txt", "g.txt"]);
    assert!(open(&repo, "h.txt", Some("index")).is_err());
    let options = anydiff_core::CompareOptions::default();
    let head = open(&repo, "", Some("HEAD")).unwrap();
    let result = anydiff_core::compare::compare(&head, &index, &options).unwrap();
    assert!(result.is_equal(), "{:?}", result.pairs);
}

#[test]
fn a_repository_with_sha256_ids() {
    let repo = TestRepo::new();
    repo.git(&["init", "-q", "-b", "main", "--object-format=sha256", "new"]);
    let root = repo.path().join("new");
    let git = |args: &[&str]| {
        let args = [
            &[
                "-C",
                "new",
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t.invalid",
            ],
            args,
        ];
        repo.git(&args.concat());
    };
    repo.write("new/a.txt", "one\n").write("new/b.txt", "b\n");
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "first"]);
    repo.write("new/a.txt", "two\n");
    git(&["mv", "b.txt", "c.txt"]);
    git(&["commit", "-q", "-a", "-m", "second"]);
    let at = |rev: Option<&str>| {
        let locator = match rev {
            Some(rev) => Locator::at_rev(&root, rev),
            None => Locator::disk(&root),
        };
        Source::open(&locator).unwrap()
    };
    let options = anydiff_core::CompareOptions::default();
    for right in [Some("HEAD"), Some("index"), None] {
        let result =
            anydiff_core::compare::compare(&at(Some("HEAD~1")), &at(right), &options).unwrap();
        let pairs: Vec<_> = result
            .pairs
            .iter()
            .filter(|pair| pair.status != anydiff_core::Status::Equal)
            .map(|pair| (pair.status, pair.path()))
            .collect();
        assert_eq!(
            pairs,
            [
                (anydiff_core::Status::Modified, "a.txt"),
                (anydiff_core::Status::Moved, "c.txt")
            ],
            "{right:?}"
        );
    }
    // A short id finds a loose object, also with what follows it.
    let first = at(Some("HEAD~1")).commit_id().unwrap().to_string();
    let head = at(Some("HEAD")).commit_id().unwrap().to_string();
    for rev in [&first[..10], &format!("{}~1", &head[..10])] {
        assert_eq!(at(Some(rev)).commit_id().unwrap().to_string(), first);
    }
    let missing = Locator::at_rev(&root, "0123456789");
    assert!(Source::open(&missing).is_err());
    // A commit with SHA-1 ids against the index
    let old = repo.path().join("old");
    repo.write("old/a.txt", "two\n").write("old/b.txt", "b\n");
    repo.git(&["add", "old"]);
    repo.git(&["commit", "-q", "-m", "old"]);
    let old = Source::open(&Locator::at_rev(&old, "HEAD")).unwrap();
    let result = anydiff_core::compare::compare(&old, &at(Some("index")), &options).unwrap();
    let statuses: Vec<_> = result.pairs.iter().map(|pair| pair.status).collect();
    assert_eq!(
        statuses,
        [anydiff_core::Status::Equal, anydiff_core::Status::Moved]
    );
    // A folder outside, with the same content under other names
    repo.write("plain/a.txt", "two\n")
        .write("plain/d.txt", "b\n");
    let plain = Source::open(&Locator::disk(repo.path().join("plain"))).unwrap();
    for left in [Some("HEAD"), Some("index"), None] {
        let result = anydiff_core::compare::compare(&at(left), &plain, &options).unwrap();
        let moved: Vec<_> = result
            .pairs
            .iter()
            .filter(|pair| pair.status == anydiff_core::Status::Moved)
            .map(|pair| pair.path())
            .collect();
        assert_eq!(moved, ["d.txt"], "{left:?}");
    }
}

#[test]
fn a_link_in_the_place_of_a_tracked_folder_is_a_link() {
    let repo = TestRepo::new();
    repo.write("dir/a.txt", "a\n");
    repo.commit("first");
    std::fs::rename(repo.path().join("dir"), repo.path().join("moved")).unwrap();
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink("moved", repo.path().join("dir"));
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir("moved", repo.path().join("dir"));
    // Windows makes links only in developer mode or for an administrator.
    if made.is_ok() {
        assert_eq!(
            paths(&open(&repo, "", None).unwrap()),
            ["dir", "moved/a.txt"]
        );
    }
}

#[test]
fn tracked_files_of_a_nested_repository_are_listed_when_ignored() {
    let repo = TestRepo::new();
    repo.write("top.txt", "t\n");
    repo.commit("first");
    repo.git(&["init", "-q", "mod"]);
    repo.write("mod/.gitignore", "*.log\n")
        .write("mod/sub/k.log", "tracked\n")
        .write("mod/other.log", "not tracked\n");
    repo.git(&["-C", "mod", "add", "-f", ".gitignore", "sub/k.log"]);
    assert_eq!(
        paths(&open(&repo, "", None).unwrap()),
        ["mod/.gitignore", "mod/sub/k.log", "top.txt"]
    );
}

#[test]
fn a_path_through_a_link_is_in_the_repository_of_the_link() {
    let repo = TestRepo::new();
    repo.write("dir/a.txt", "first\n");
    repo.commit("first");
    std::fs::rename(repo.path().join("dir"), repo.path().join("moved")).unwrap();
    repo.git(&["init", "-q", "../other"]);
    repo.write("../other/a.txt", "other\n");
    let other = repo.path().join("../other");
    repo.git(&["-C", "../other", "add", "."]);
    let user = ["-c", "user.name=t", "-c", "user.email=t@t.invalid"];
    let commit = ["commit", "-q", "-m", "other"];
    repo.git(&[&["-C", "../other"][..], &user, &commit].concat());
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&other, repo.path().join("dir"));
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_dir(&other, repo.path().join("dir"));
    // Windows makes links only in developer mode or for an administrator.
    if made.is_ok() {
        assert_eq!(read(&repo, "dir/a.txt", Some("HEAD")), "first\n");
    }
}

#[test]
fn a_folder_that_became_a_submodule_is_found_in_an_old_commit() {
    let repo = TestRepo::new();
    repo.write("v/m/a.txt", "a\n");
    let first = repo.commit("first");
    repo.git(&["init", "-q", "v/m"]);
    assert_eq!(read(&repo, "v/m/a.txt", Some(first.trim())), "a\n");
}
