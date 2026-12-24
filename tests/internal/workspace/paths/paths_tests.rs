use super::*;
use std::fs;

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
    assert_eq!(
        Workspace::open(repo.join("src"))
            .unwrap()
            .project_identity()
            .unwrap(),
        identity
    );
    assert_eq!(
        Workspace::open(&worktree)
            .unwrap()
            .project_identity()
            .unwrap(),
        identity
    );
    assert_eq!(
        Workspace::open(&plain).unwrap().project_identity().unwrap(),
        plain.canonicalize().unwrap()
    );
}
