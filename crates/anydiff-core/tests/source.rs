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
