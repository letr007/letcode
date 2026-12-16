use super::*;
use std::fs;

fn edit(find: &str, replace: &str) -> MemoryEdit {
    MemoryEdit {
        find: find.into(),
        replace: replace.into(),
    }
}

#[test]
fn worktrees_and_subdirectories_share_the_repository_identity() {
    let root = tempfile::tempdir().unwrap();
    let repo = root.path().join("repo");
    let git_dir = repo.join(".git");
    let worktree_git_dir = git_dir.join("worktrees").join("feature");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(&worktree_git_dir).unwrap();
    fs::write(worktree_git_dir.join("commondir"), "../..\n").unwrap();
    let worktree = root.path().join("feature");
    fs::create_dir_all(&worktree).unwrap();
    fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", worktree_git_dir.display()),
    )
    .unwrap();
    let plain = root.path().join("plain");
    fs::create_dir_all(&plain).unwrap();

    let identity = git_dir.canonicalize().unwrap();
    assert_eq!(project_identity(&repo.join("src")).unwrap(), identity);
    assert_eq!(project_identity(&worktree).unwrap(), identity);
    assert_eq!(
        project_identity(&plain).unwrap(),
        plain.canonicalize().unwrap()
    );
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
    let files = MemoryFiles::new(config.path(), workspace.path(), 4, 8).unwrap();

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
    assert_eq!(files.snapshot().unwrap().project, "p\n");
}
