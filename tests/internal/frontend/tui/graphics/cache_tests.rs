use super::*;

#[test]
fn markdown_preview_reads_only_regular_workspace_images() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let workspace = root.join("project");
    std::fs::create_dir(&workspace).unwrap();
    let name = "日落.png";
    RgbaImage::new(44, 20).save(workspace.join(name)).unwrap();
    assert!(workspace_image_path(name));
    let bytes = workspace_bytes(&workspace, name).unwrap();
    assert_eq!(
        decode(bytes, (44, 10), (10, 20)).unwrap().dimensions(),
        (440, 200)
    );
    for path in [
        "https://host/image.png",
        "file:///tmp/x.gif",
        "../x.jpg",
        "/tmp/x.png",
        "data:image/png;base64,AA==",
        "./a.txt",
    ] {
        assert!(!workspace_image_path(path));
    }
    #[cfg(unix)]
    {
        std::fs::write(root.join("other.png"), b"private").unwrap();
        std::os::unix::fs::symlink(root.join("other.png"), workspace.join("link.png")).unwrap();
        assert!(workspace_bytes(&workspace, "link.png").is_none());
    }
}
