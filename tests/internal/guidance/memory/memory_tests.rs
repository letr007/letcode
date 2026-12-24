use super::*;
use std::fs;

fn edit(find: &str, replace: &str) -> MemoryEdit {
    MemoryEdit {
        find: find.into(),
        replace: replace.into(),
    }
}

#[test]
fn edits_require_a_unique_match_and_empty_find_appends() {
    let updated = apply_edits("- a\n", &[edit("", "- b"), edit("- a", "- c")]).unwrap();
    assert_eq!(updated, "- c\n- b\n");
    assert!(apply_edits("x x", &[edit("x", "y")]).is_err());
    assert!(apply_edits("x", &[edit("z", "y")]).is_err());
}

#[test]
fn edit_over_the_limit_leaves_the_file_unchanged() {
    let config = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let files = MemoryFiles::new(
        config.path(),
        &crate::workspace::Workspace::open(workspace.path()).unwrap(),
        4,
        8,
    )
    .unwrap();

    assert_eq!(
        files.edit(MemoryScope::User, &[edit("", "记忆")]).unwrap(),
        3
    );
    assert!(files.edit(MemoryScope::User, &[edit("", "超限")]).is_err());
    assert_eq!(
        fs::read_to_string(files.path(MemoryScope::User)).unwrap(),
        "记忆\n"
    );

    files.edit(MemoryScope::Project, &[edit("", "p")]).unwrap();
    let read = files.read_project(workspace.path()).unwrap();
    assert_eq!(read.content.as_deref(), Some("p\n"));
    let (snapshot, errors) = files.snapshot();
    assert!(errors.is_empty());
    assert_eq!(snapshot.project.unwrap().content, "p\n");
}

#[test]
fn snapshot_skips_only_unreadable_files() {
    let root = tempfile::tempdir().unwrap();
    let files = MemoryFiles::new(
        root.path(),
        &crate::workspace::Workspace::open(root.path()).unwrap(),
        4,
        8,
    )
    .unwrap();
    let user = files.path(MemoryScope::User);
    let project = files.path(MemoryScope::Project);
    fs::write(&user, [0xff]).unwrap();
    let (snapshot, errors) = files.snapshot();
    assert!(snapshot.user.is_none());
    let empty = snapshot.project.unwrap();
    assert!(empty.content.is_empty());
    assert_eq!(empty.limit, 8);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].to_string().contains(&user.display().to_string()));
    assert_eq!(
        errors[0].downcast_ref::<std::io::Error>().unwrap().kind(),
        std::io::ErrorKind::InvalidData
    );

    files
        .edit(MemoryScope::Project, &[edit("", "项目")])
        .unwrap();
    let (snapshot, errors) = files.snapshot();
    assert_eq!(errors.len(), 1);
    assert_eq!(snapshot.project.unwrap().content, "项目\n");

    fs::write(&project, [0xff]).unwrap();
    let (snapshot, errors) = files.snapshot();
    assert!(snapshot.user.is_none() && snapshot.project.is_none());
    assert_eq!(errors.len(), 2);
    for path in [user, project] {
        assert!(
            errors
                .iter()
                .any(|error| error.to_string().contains(&path.display().to_string()))
        );
    }
}

#[cfg(any(unix, windows))]
mod integration_tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    #[test]
    fn concurrent_memory_edits_use_the_last_committed_content() {
        const ROOT: &str = "LETCODE_TEST_MEMORY_DIR";
        const WRITER: &str = "LETCODE_TEST_MEMORY_WRITER";
        const FIND: &str = "LETCODE_TEST_MEMORY_FIND";
        if let Some(root) = std::env::var_os(ROOT) {
            let root = PathBuf::from(root);
            let writer = std::env::var(WRITER).unwrap();
            let find = std::env::var(FIND).unwrap();
            let files = MemoryFiles::new(
                &root,
                &crate::workspace::Workspace::open(&root).unwrap(),
                4,
                4,
            )
            .unwrap();
            files
                .edit(MemoryScope::Project, &[edit("", &writer)])
                .unwrap();
            fs::write(root.join(format!("{writer}.ready")), "").unwrap();
            let outcome = files.edit(MemoryScope::User, &[edit(&find, &writer)]);
            let error = outcome.err().map(|e| e.to_string()).unwrap_or_default();
            fs::write(root.join(format!("{writer}.result")), error).unwrap();
            return;
        }

        for (initial, find, rejection) in [
            ("", "", None),
            ("原", "原", Some("matched 0 times")),
            ("原", "", Some("over the 4 character limit")),
        ] {
            let root = tempfile::tempdir().unwrap();
            let directory = root.path();
            let files = MemoryFiles::new(
                directory,
                &crate::workspace::Workspace::open(directory).unwrap(),
                4,
                4,
            )
            .unwrap();
            if !initial.is_empty() {
                files.edit(MemoryScope::User, &[edit("", initial)]).unwrap();
            }
            let lock =
                crate::configuration::acquire_config_lock(&files.path(MemoryScope::User)).unwrap();
            let writers = ["甲", "乙"];
            let mut children = writers.map(|writer| {
                Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "guidance::memory::tests::integration_tests::concurrent_memory_edits_use_the_last_committed_content",
                    ])
                    .env(ROOT, directory)
                    .env(WRITER, writer)
                    .env(FIND, find)
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap()
            });
            let deadline = Instant::now() + Duration::from_secs(10);
            while !writers
                .iter()
                .all(|writer| directory.join(format!("{writer}.ready")).exists())
            {
                assert!(
                    Instant::now() < deadline,
                    "project edits blocked by the user lock"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(100));
            let waiting = children
                .iter_mut()
                .all(|child| child.try_wait().unwrap().is_none());
            drop(lock);
            for child in children {
                let output = child.wait_with_output().unwrap();
                assert!(
                    output.status.success(),
                    "{}",
                    String::from_utf8_lossy(&output.stdout)
                );
            }
            assert!(waiting, "both user edits must wait for the lock");
            let (snapshot, errors) = files.snapshot();
            assert!(errors.is_empty());
            let user = snapshot.user.unwrap().content;
            assert!(matches!(
                snapshot.project.unwrap().content.as_str(),
                "甲\n乙\n" | "乙\n甲\n"
            ));
            let results = writers.map(|writer| {
                fs::read_to_string(directory.join(format!("{writer}.result"))).unwrap()
            });
            if let Some(reason) = rejection {
                let winner = results.iter().position(String::is_empty).unwrap();
                assert!(results[1 - winner].contains(reason));
                let prefix = if find.is_empty() { "原\n" } else { "" };
                assert_eq!(user, format!("{prefix}{}\n", writers[winner]));
            } else {
                assert!(results.iter().all(String::is_empty));
                assert!(matches!(user.as_str(), "甲\n乙\n" | "乙\n甲\n"));
            }
        }
    }
}
