use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new() -> Self {
        let unique = format!(
            "letcode-skills-{}-{}-{}",
            std::process::id(),
            TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system time")
                .as_nanos()
        );
        let path = std::env::temp_dir().join(unique);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_skill(base: &Path, root: &str, dir: &str, content: &str) -> PathBuf {
    let skill_dir = base.join(root).join(dir);
    fs::create_dir_all(&skill_dir).expect("create skill dir");
    let path = skill_dir.join(SKILL_FILE_NAME);
    fs::write(&path, content).expect("write skill file");
    path
}

fn load_test_registry(config_dir: &Path, workspace_root: &Path) -> Result<SkillRegistry> {
    SkillRegistry::load_from_roots(skill_roots(
        config_dir,
        &crate::workspace::Workspace::open(workspace_root)?,
        false,
    ))
}

#[test]
fn parses_skill_markdown_frontmatter_and_body() {
    let parsed = parse_skill_markdown(
            "---\nname: rust-audit\ndescription: \"Inspect Rust code\"\nignored: value\n---\n# Heading\nUse this skill.\n",
        )
        .expect("skill parses");

    assert_eq!(parsed.name, "rust-audit");
    assert_eq!(parsed.description, "Inspect Rust code");
    assert_eq!(parsed.body, "# Heading\nUse this skill.");
}

#[test]
fn parser_rejects_invalid_skill_markdown() {
    let error = parse_skill_markdown("name: nope\ndescription: missing frontmatter\n")
        .expect_err("invalid skill should fail");
    assert!(
        error
            .to_string()
            .contains("missing opening frontmatter delimiter")
    );
}

#[test]
fn registry_reports_individual_skill_errors_and_keeps_loading() {
    let temp = TempDir::new();
    let bad_name = write_skill(
        temp.path(),
        "config/skills",
        "bad-name",
        "---\nname: Rust Audit\ndescription: Inspect Rust code\n---\n# Rust\n",
    );
    let unreadable = write_skill(temp.path(), "config/skills", "bad-text", "");
    fs::write(&unreadable, [0xff]).unwrap();
    let large_body = "x".repeat(MAX_SKILL_MD_BYTES as usize + 1);
    let oversized = write_skill(
        temp.path(),
        "config/skills",
        "large-skill",
        &format!("---\nname: large-skill\ndescription: Large\n---\n{large_body}"),
    );
    write_skill(
        temp.path(),
        "config/skills",
        "rust-audit",
        "---\nname: rust-audit\ndescription: Inspect Rust code\n---\n# Rust\n",
    );

    let registry = load_test_registry(&temp.path().join("config"), temp.path()).unwrap();
    assert_eq!(registry.get("rust-audit").unwrap().body, "# Rust");
    assert_eq!(registry.cards().len(), BUILTIN_SKILL_CONTENTS.len() + 1);
    let errors = registry.errors();
    assert_eq!(errors.len(), 3);
    for (path, reason) in [
        (bad_name, "lowercase kebab-case"),
        (unreadable, "failed to read skill file"),
        (oversized, "is too large"),
    ] {
        let error = errors.iter().find(|error| error.path == path).unwrap();
        assert!(error.reason.contains(reason), "{error:?}");
    }
}

#[test]
fn registry_discovers_config_and_workspace_skills() {
    let temp = TempDir::new();
    write_skill(
        temp.path(),
        "config/skills",
        "rust-audit",
        "---\nname: rust-audit\ndescription: Inspect Rust code\n---\n# Rust\n",
    );
    write_skill(
        temp.path(),
        ".letcode/skills",
        "project-skill",
        "---\nname: project-skill\ndescription: Project-local helper\n---\n# Project\n",
    );

    let registry =
        load_test_registry(&temp.path().join("config"), temp.path()).expect("registry loads");
    let cards = registry.cards();

    for name in [
        "customize-letcode",
        "git",
        "verification-planning",
        "worktrees",
        "simplify",
    ] {
        let card = cards
            .iter()
            .find(|card| card.name == name)
            .unwrap_or_else(|| panic!("missing built-in skill {name}"));
        assert_eq!(card.location, BUILTIN_SKILL_LOCATION);
        assert!(registry.list_resource_paths(name).unwrap().is_empty());
    }
    assert!(cards.iter().any(|card| card.name == "rust-audit"));
    assert!(cards.iter().any(|card| card.location == ".letcode/skills"));
    assert_eq!(cards.len(), 7);
}

#[test]
fn disk_skill_overrides_same_named_builtin() {
    let temp = TempDir::new();
    write_skill(
        temp.path(),
        "config/skills",
        "git",
        "---\nname: git\ndescription: Local Git workflow\n---\n# Local Git\n",
    );

    let registry =
        load_test_registry(&temp.path().join("config"), temp.path()).expect("registry loads");
    let git = registry.get("git").expect("git skill");

    assert_eq!(git.location, "letcode config skills");
    assert_eq!(git.description, "Local Git workflow");
    assert_eq!(git.body, "# Local Git");
}

#[test]
fn invalid_project_skill_preserves_the_valid_user_definition() {
    let temp = TempDir::new();
    let user = write_skill(
        temp.path(),
        "config/skills",
        "git",
        "---\nname: git\ndescription: Local Git workflow\n---\n# Local Git\n",
    );
    let project = write_skill(
        temp.path(),
        ".letcode/skills",
        "git",
        "---\nname: wrong-name\ndescription: Desc\n---\nBody\n",
    );

    let registry = load_test_registry(&temp.path().join("config"), temp.path()).unwrap();
    assert_eq!(registry.get("git").unwrap().path, user);
    let [error] = registry.errors() else {
        panic!("expected one invalid project skill");
    };
    assert_eq!(error.path, project.canonicalize().unwrap());
    assert!(error.reason.contains("must match name 'wrong-name'"));
}

#[test]
fn registry_reports_a_non_directory_skill_root_as_a_load_failure() {
    let temp = TempDir::new();
    fs::write(temp.path().join("skills"), "file").unwrap();
    let error = load_test_registry(temp.path(), temp.path()).unwrap_err();
    assert!(error.to_string().contains("skills root is not a directory"));
}

mod integration_tests {
    use super::*;
    use crate::tool::{
        ToolHandler,
        skill::{SkillResourceReadTool, SkillTool},
    };
    use serde_json::json;
    use std::sync::Arc;

    #[tokio::test]
    async fn skill_tool_rejects_unknown_skill() {
        let registry = Arc::new(SkillRegistry::default());
        let tool = SkillTool::new(registry);
        let error = tool
            .execute(json!({"name": "missing"}))
            .await
            .expect_err("unknown skill should fail");

        assert!(error.to_string().contains("unknown skill: missing"));
    }

    #[tokio::test]
    async fn skill_resource_read_tool_rejects_absolute_and_parent_paths() {
        let temp = TempDir::new();
        let skill_dir = temp.path().join("config/skills/rust-audit");
        fs::create_dir_all(skill_dir.join("docs")).expect("create docs dir");
        fs::write(
            skill_dir.join(SKILL_FILE_NAME),
            "---\nname: rust-audit\ndescription: Inspect Rust code\n---\n# Rust\n",
        )
        .expect("write skill file");
        fs::write(skill_dir.join("docs/guide.txt"), "hello").expect("write guide");

        let registry = Arc::new(
            load_test_registry(&temp.path().join("config"), temp.path()).expect("registry"),
        );
        let tool = SkillResourceReadTool::new(registry);

        let absolute_error = tool
            .execute(json!({"name": "rust-audit", "path": "/tmp/nope.txt"}))
            .await
            .expect_err("absolute path should fail");
        assert!(absolute_error.to_string().contains("must be relative"));

        let traversal_error = tool
            .execute(json!({"name": "rust-audit", "path": "../secret.txt"}))
            .await
            .expect_err("traversal path should fail");
        assert!(
            traversal_error
                .to_string()
                .contains("must not contain '..'")
        );
    }
}
