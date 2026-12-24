use super::*;
use std::fs;

fn config(model: &str) -> String {
    format!(
        r#"config_version = 1
[providers.primary]
base_url = "https://primary.invalid/v1"
auth.type = "none"
protocol = "responses"
model = "{model}"
"#
    )
}

fn subscribe(
    snapshot: &ConfigSnapshot,
) -> (ConfigSubscription, mpsc::UnboundedReceiver<ConfigUpdate>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let subscription = snapshot.subscribe(move |update| {
        tx.send(update).unwrap();
    });
    (subscription, rx)
}

async fn receive(rx: &mut mpsc::UnboundedReceiver<ConfigUpdate>) -> ConfigUpdate {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("configuration update")
        .expect("live subscription")
}

#[tokio::test]
async fn subscriptions_share_updates_and_keep_the_latest_valid_snapshot() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("letcode.toml");
    fs::write(&path, config("a")).unwrap();
    let configuration = Configuration::watch(AppConfig::load_from_path(&path).unwrap()).unwrap();
    let initial = configuration.snapshot();
    let (first, mut first_rx) = subscribe(&initial);
    let (second, mut second_rx) = subscribe(&initial);
    fs::write(&path, config("b")).unwrap();
    let ConfigUpdate::Snapshot(b) = receive(&mut first_rx).await else {
        panic!("expected b")
    };
    let ConfigUpdate::Snapshot(shared) = receive(&mut second_rx).await else {
        panic!("expected b")
    };
    assert_eq!(b.active_route().model, "b");
    assert!(Arc::ptr_eq(&b, &shared));
    drop(first);
    assert!(first_rx.is_closed());

    fs::write(&path, config("b")).unwrap();
    fs::write(&path, "invalid = [").unwrap();
    let ConfigUpdate::Failed(failure) = receive(&mut second_rx).await else {
        panic!("a duplicate notification must not republish b");
    };
    assert!(failure.contains("failed to parse config file"));
    assert_eq!(configuration.snapshot().config.active_route().model, "b");
    let (late, mut late_rx) = subscribe(&initial);
    let ConfigUpdate::Snapshot(current) = receive(&mut late_rx).await else {
        panic!("expected b")
    };
    assert!(Arc::ptr_eq(&current, &configuration.snapshot().config));
    assert!(matches!(receive(&mut late_rx).await, ConfigUpdate::Failed(error) if error == failure));

    drop(initial);
    drop(configuration);
    drop(second);
    fs::write(&path, config("d")).unwrap();
    let ConfigUpdate::Snapshot(updated) = receive(&mut late_rx).await else {
        panic!("expected d");
    };
    assert_eq!(updated.active_route().model, "d");
    drop(late);
    assert!(late_rx.is_closed());
}

#[tokio::test]
async fn watcher_observes_edits_between_initial_load_and_registration() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("letcode.toml");
    fs::write(&path, config("a")).unwrap();
    let initial = AppConfig::load_from_path(&path).unwrap();
    fs::write(&path, config("b")).unwrap();
    let configuration = Configuration::watch(initial).unwrap();
    assert_eq!(configuration.snapshot().config.active_route().model, "b");

    let initial = AppConfig::load_from_path(&path).unwrap();
    fs::write(&path, "invalid = [").unwrap();
    let with_error = Configuration::watch(initial).unwrap();
    let snapshot = with_error.snapshot();
    assert_eq!(snapshot.config.active_route().model, "b");
    let (_subscription, mut rx) = subscribe(&snapshot);
    assert!(
        matches!(receive(&mut rx).await, ConfigUpdate::Failed(error) if error.contains("failed to parse config file"))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_target_replacement_keeps_the_configured_base_directory() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let target = directory.path().join("target.toml");
    fs::write(&target, config("a")).unwrap();
    let parent = directory.path().join("alias");
    fs::create_dir(&parent).unwrap();
    let alias = parent.join("letcode.toml");
    symlink(&target, &alias).unwrap();
    let source = Configuration::watch(AppConfig::load_from_path(&alias).unwrap()).unwrap();
    let (_subscription, mut rx) = subscribe(&source.snapshot());
    let temp = directory.path().join("replacement.toml");
    fs::write(&temp, config("b")).unwrap();
    fs::rename(temp, target).unwrap();
    let ConfigUpdate::Snapshot(updated) = receive(&mut rx).await else {
        panic!("expected b")
    };
    assert_eq!(updated.active_route().model, "b");
    assert_eq!(updated.global.sessions_dir, parent.join("sessions"));
}
