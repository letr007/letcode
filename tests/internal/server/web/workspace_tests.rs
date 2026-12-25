#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use super::*;
#[cfg(unix)]
use tempfile::TempDir;

#[cfg(unix)]
const READY_SCRIPT: &str = "#!/bin/sh\nread -r _bootstrap\nprintf '{\"address\":\"127.0.0.1:34567\"}\\n'\nwhile read -r _line; do :; done\nexit 0\n";

#[cfg(unix)]
const FAIL_SCRIPT: &str = "#!/bin/sh\nread -r _bootstrap\nexit 3\n";

#[cfg(unix)]
const SLOW_BY_MARKER_SCRIPT: &str = "#!/bin/sh\nread -r _bootstrap\nif [ -f slow ]; then sleep 2; fi\nprintf '{\"address\":\"127.0.0.1:34567\"}\\n'\nwhile read -r _line; do :; done\nexit 0\n";

#[cfg(unix)]
fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join(name);
    std::fs::write(&path, body).expect("write script");
    let mut permissions = std::fs::metadata(&path)
        .expect("script metadata")
        .permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).expect("script permissions");
    path
}

#[cfg(unix)]
fn make_manager(config_dir: &Path, executable: &Path, initial: &Path) -> WorkspaceManager {
    WorkspaceManager::with_executable(
        executable.to_path_buf(),
        config_dir,
        config_dir.join("letcode.toml"),
        "install-test".to_string(),
        "http://127.0.0.1:1/callback".to_string(),
        initial.to_path_buf(),
    )
    .expect("workspace manager")
}

#[cfg(unix)]
#[tokio::test]
async fn canonical_workspace_paths_deduplicate() {
    let tmp = TempDir::new().expect("temp dir");
    let executable = write_script(tmp.path(), "ready.sh", READY_SCRIPT);
    let workspace = tmp.path().join("alpha");
    std::fs::create_dir_all(&workspace).expect("workspace dir");
    let manager = make_manager(tmp.path(), &executable, &workspace);
    let default_id = manager.default_id().to_string();

    let variant = workspace.join(".");
    let first = manager
        .open(&variant.display().to_string())
        .await
        .expect("open variant");
    let second = manager
        .open(&workspace.display().to_string())
        .await
        .expect("open canonical");
    assert_eq!(first.id, default_id);
    assert_eq!(second.id, default_id);
    assert_eq!(manager.list().await.len(), 1);

    manager.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn start_failure_is_reported() {
    let tmp = TempDir::new().expect("temp dir");
    let executable = write_script(tmp.path(), "fail.sh", FAIL_SCRIPT);
    let workspace = tmp.path().join("alpha");
    std::fs::create_dir_all(&workspace).expect("workspace dir");
    let manager = make_manager(tmp.path(), &executable, &workspace);
    let id = manager.default_id().to_string();

    let error = match manager.start(&id).await {
        Ok(_) => panic!("worker without ready line must fail"),
        Err(error) => error,
    };
    assert!(!error.to_string().is_empty());

    let views = manager.list().await;
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].status, "failed");
    assert!(views[0].error.is_some());

    manager.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn worker_lifecycle_and_token_isolation() {
    let tmp = TempDir::new().expect("temp dir");
    let executable = write_script(tmp.path(), "ready.sh", READY_SCRIPT);
    let workspace = tmp.path().join("alpha");
    std::fs::create_dir_all(&workspace).expect("workspace dir");
    let manager = make_manager(tmp.path(), &executable, &workspace);
    let id = manager.default_id().to_string();

    let view = manager.start(&id).await.expect("start worker");
    assert_eq!(view.status, "running");

    let endpoint = manager.endpoint(&id).await.expect("endpoint");
    assert_eq!(endpoint.base_url, "http://127.0.0.1:34567");
    assert!(!endpoint.remote);
    assert!(!endpoint.token.is_empty());

    let manifest =
        std::fs::read_to_string(tmp.path().join("web_workspaces.json")).expect("manifest");
    assert!(!manifest.contains(&endpoint.token));
    let serialized = serde_json::to_string(&view).expect("view json");
    assert!(!serialized.contains(&endpoint.token));

    manager.stop(&id).await.expect("stop worker");
    let views = manager.list().await;
    assert_eq!(views[0].status, "stopped");
    assert!(views[0].error.is_none());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_open_shares_one_worker() {
    let tmp = TempDir::new().expect("temp dir");
    let script = READY_SCRIPT.replacen(
        "read -r _bootstrap\n",
        "read -r _bootstrap\nprintf 'started\\n' >> starts\n",
        1,
    );
    let executable = write_script(tmp.path(), "ready.sh", &script);
    let initial = tmp.path().join("alpha");
    let workspace = tmp.path().join("beta");
    std::fs::create_dir_all(&initial).expect("initial dir");
    std::fs::create_dir_all(&workspace).expect("workspace dir");
    let manager = Arc::new(make_manager(tmp.path(), &executable, &initial));
    let barrier = Arc::new(tokio::sync::Barrier::new(8));

    let mut tasks = Vec::new();
    for _ in 0..8 {
        let manager = manager.clone();
        let barrier = barrier.clone();
        let path = workspace.display().to_string();
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            manager.open(&path).await
        }));
    }
    let mut ids = std::collections::HashSet::new();
    for task in tasks {
        ids.insert(task.await.expect("join").expect("open").id);
    }

    assert_eq!(ids.len(), 1);
    let views = manager.list().await;
    assert_eq!(views.len(), 2);
    let started = views.iter().find(|view| ids.contains(&view.id)).unwrap();
    assert_eq!(started.status, "running");
    let starts = std::fs::read_to_string(workspace.join("starts")).expect("worker starts");
    assert_eq!(starts.lines().count(), 1);
    manager.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn missing_workspace_survives_restart_and_fails_visibly() {
    let tmp = TempDir::new().expect("temp dir");
    let executable = write_script(tmp.path(), "ready.sh", READY_SCRIPT);
    let workspace = tmp.path().join("alpha");
    let extra = tmp.path().join("beta");
    std::fs::create_dir_all(&workspace).expect("workspace dir");
    std::fs::create_dir_all(&extra).expect("extra dir");

    {
        let manager = make_manager(tmp.path(), &executable, &workspace);
        let view = manager
            .open(&extra.display().to_string())
            .await
            .expect("open extra");
        manager.stop(&view.id).await.expect("stop extra");
        manager.shutdown().await;
    }
    std::fs::remove_dir_all(&extra).expect("remove extra");

    let manager = make_manager(tmp.path(), &executable, &workspace);
    let views = manager.list().await;
    let missing = views
        .iter()
        .find(|view| view.path.ends_with("beta"))
        .expect("missing workspace dropped from registry");
    assert_eq!(missing.status, "stopped");
    let id = missing.id.clone();

    assert!(manager.start(&id).await.is_err());
    let failed = manager
        .list()
        .await
        .into_iter()
        .find(|view| view.id == id)
        .expect("missing workspace view");
    assert_eq!(failed.status, "failed");
    assert!(failed.error.is_some());
    manager.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn cancelled_start_reports_failure() {
    let tmp = TempDir::new().expect("temp dir");
    let executable = write_script(tmp.path(), "worker.sh", SLOW_BY_MARKER_SCRIPT);
    let workspace = tmp.path().join("slow");
    std::fs::create_dir_all(&workspace).expect("workspace dir");
    std::fs::write(workspace.join("slow"), b"").expect("slow marker");
    let manager = Arc::new(make_manager(tmp.path(), &executable, &workspace));
    let id = manager.default_id().to_string();

    let starter = {
        let manager = manager.clone();
        let id = id.clone();
        tokio::spawn(async move { manager.start(&id).await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    starter.abort();
    let _ = starter.await;

    let views = manager.list().await;
    assert_eq!(views.len(), 1);
    assert_eq!(
        views[0].status, "failed",
        "cancelled start left status {}",
        views[0].status
    );
    manager.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn starting_one_workspace_does_not_block_another() {
    let tmp = TempDir::new().expect("temp dir");
    let executable = write_script(tmp.path(), "worker.sh", SLOW_BY_MARKER_SCRIPT);
    let slow_dir = tmp.path().join("slow");
    std::fs::create_dir_all(&slow_dir).expect("slow dir");
    std::fs::write(slow_dir.join("slow"), b"").expect("slow marker");
    let fast_dir = tmp.path().join("fast");
    std::fs::create_dir_all(&fast_dir).expect("fast dir");

    let manager = Arc::new(make_manager(tmp.path(), &executable, &slow_dir));
    let slow_id = manager.default_id().to_string();
    let fast = manager
        .open(&fast_dir.display().to_string())
        .await
        .expect("register fast");
    manager.stop(&fast.id).await.expect("stop fast");

    let slow_manager = manager.clone();
    let slow_task = tokio::spawn(async move { slow_manager.start(&slow_id).await });
    tokio::time::sleep(Duration::from_millis(200)).await;

    let fast_manager = manager.clone();
    let fast_id = fast.id.clone();
    let fast_start = tokio::time::timeout(Duration::from_secs(1), async move {
        fast_manager.start(&fast_id).await
    })
    .await;
    assert!(
        matches!(fast_start, Ok(Ok(_))),
        "fast workspace start blocked behind slow workspace"
    );

    let slow = slow_task.await.expect("slow task").expect("slow start");
    assert_eq!(slow.status, "running");
    manager.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn remote_workspace_probe_open_persist_and_lifecycle() {
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use tokio::net::TcpListener;

    const REMOTE_TOKEN: &str = "remote-secret-token";
    fn check_auth(headers: &HeaderMap) -> Result<(), StatusCode> {
        let auth = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok());
        if auth == Some("Bearer remote-secret-token") {
            Ok(())
        } else {
            Err(StatusCode::UNAUTHORIZED)
        }
    }

    let app = Router::new()
        .route(
            "/v1/health",
            get(|| async {
                Json(serde_json::json!({
                    "ok": true,
                    "version": "0.35.0",
                    "protocol_version": 1,
                    "web_enabled": false,
                }))
            }),
        )
        .route(
            "/v1/workspaces",
            get(|headers: HeaderMap| async move {
                check_auth(&headers)?;
                Ok::<_, StatusCode>(Json(serde_json::json!({
                    "default_workspace_id": "remote-ws-1",
                    "workspaces": [{
                        "id": "remote-ws-1",
                        "name": "srv-repo",
                        "path": "/srv/repo",
                        "status": "running",
                        "error": null,
                    }],
                })))
            })
            .post(
                |headers: HeaderMap, Json(body): Json<serde_json::Value>| async move {
                    check_auth(&headers)?;
                    let path = body["path"].as_str().unwrap_or("/srv/other").to_string();
                    Ok::<_, StatusCode>(Json(serde_json::json!({
                        "id": "remote-ws-2",
                        "name": "other",
                        "path": path,
                        "status": "running",
                        "error": null,
                    })))
                },
            ),
        )
        .route(
            "/v1/workspaces/{id}/start",
            post(
                |headers: HeaderMap, axum::extract::Path(id): axum::extract::Path<String>| async move {
                    check_auth(&headers)?;
                    Ok::<_, StatusCode>(Json(serde_json::json!({
                        "id": id,
                        "name": "srv-repo",
                        "path": "/srv/repo",
                        "status": "running",
                        "error": null,
                    })))
                },
            ),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base_url = format!("http://{addr}");

    let tmp = TempDir::new().expect("temp dir");
    let executable = write_script(tmp.path(), "ready.sh", READY_SCRIPT);
    let local_ws = tmp.path().join("local");
    std::fs::create_dir_all(&local_ws).expect("local ws");
    let manager = make_manager(tmp.path(), &executable, &local_ws);

    assert!(
        manager
            .probe_remote(&base_url, "wrong-token")
            .await
            .is_err()
    );
    assert!(
        manager
            .probe_remote("http://user:pass@127.0.0.1:8787", REMOTE_TOKEN)
            .await
            .is_err()
    );

    let probe = manager
        .probe_remote(&base_url, REMOTE_TOKEN)
        .await
        .expect("probe remote");
    assert_eq!(probe.default_workspace_id.as_deref(), Some("remote-ws-1"));
    assert_eq!(probe.workspaces.len(), 1);

    let view = manager
        .open_remote(OpenRemoteWorkspaceInput {
            url: base_url.clone(),
            token: REMOTE_TOKEN.to_string(),
            workspace_id: Some("remote-ws-1".to_string()),
            path: None,
            name: Some("Prod Box".to_string()),
        })
        .await
        .expect("open remote");
    assert_eq!(view.name, "Prod Box");
    assert_eq!(view.path, "/srv/repo");
    assert_eq!(view.status, "running");
    assert_eq!(view.remote_url.as_deref(), Some(base_url.as_str()));
    assert_eq!(view.remote_workspace_id.as_deref(), Some("remote-ws-1"));
    assert!(!serde_json::to_string(&view).unwrap().contains(REMOTE_TOKEN));

    let endpoint = manager.endpoint(&view.id).await.expect("remote endpoint");
    assert!(endpoint.remote);
    assert_eq!(endpoint.base_url, format!("{base_url}/w/remote-ws-1"));
    assert_eq!(endpoint.token, REMOTE_TOKEN);

    manager.stop(&view.id).await.expect("disconnect remote");
    assert!(manager.endpoint(&view.id).await.is_err());

    let reloaded = make_manager(tmp.path(), &executable, &local_ws);
    let persisted = reloaded
        .list()
        .await
        .into_iter()
        .find(|item| item.id == view.id)
        .expect("persisted remote workspace");
    assert_eq!(persisted.status, "stopped");
    assert_eq!(persisted.remote_url.as_deref(), Some(base_url.as_str()));

    let reconnected = reloaded.start(&view.id).await.expect("reconnect remote");
    assert_eq!(reconnected.status, "running");

    assert!(reloaded.remove(&view.id).await.is_err());
    reloaded.stop(&view.id).await.expect("stop remote");
    reloaded.remove(&view.id).await.expect("remove remote");
    assert!(reloaded.list().await.iter().all(|item| item.id != view.id));

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn remote_client_syncs_its_own_workspaces_and_shares_configuration() {
    use axum::{Json, Router, routing::get};
    use serde_json::json;
    let directory = Arc::new(StdMutex::new(vec![
        json!({"id":"alpha", "name":"alpha", "path":"/alpha", "status":"running"}),
        json!({"id":"nested", "name":"nested", "path":"/nested", "status":"running", "remote_url":"https://nested.invalid"}),
    ]));
    let source = directory.clone();
    let app = Router::new().route(
        "/v1/workspaces",
        get(move || async move {
            Json(json!({"default_workspace_id":"alpha", "workspaces":*source.lock().unwrap()}))
        }),
    );
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let tmp = TempDir::new().unwrap();
    let exe = write_script(tmp.path(), "ready.sh", READY_SCRIPT);
    let manager = make_manager(tmp.path(), &exe, tmp.path());
    let views = manager
        .connect_remote(OpenRemoteWorkspaceInput {
            url: url.clone(),
            token: "example-client".into(),
            name: Some("Office".into()),
            path: None,
            workspace_id: None,
        })
        .await
        .unwrap();
    assert_eq!(views.len(), 1);
    let id = &views[0].id;
    directory
        .lock()
        .unwrap()
        .push(json!({"id":"beta", "name":"beta", "path":"/beta", "status":"stopped"}));
    let mounts = manager.sync_remote(id).await.unwrap();
    assert_eq!(mounts.len(), 2);
    assert_eq!(
        mounts.iter().find(|item| item.id == *id).unwrap().status,
        "running"
    );
    assert_eq!(
        mounts.iter().find(|item| item.id != *id).unwrap().status,
        "stopped"
    );
    assert!(
        !serde_json::to_string(&mounts)
            .unwrap()
            .contains("example-client")
    );
    let restored = make_manager(tmp.path(), &exe, tmp.path());
    for item in &mounts {
        assert_eq!(item.remote_client_name.as_deref(), Some("Office"));
        let endpoint = restored.remote_client_endpoint(&item.id).unwrap();
        assert_eq!(endpoint.base_url, url);
        assert_eq!(endpoint.token, "example-client");
    }
    directory.lock().unwrap().clear();
    assert!(restored.sync_remote(id).await.unwrap().is_empty());
    let restored = make_manager(tmp.path(), &exe, tmp.path());
    let client_id = &restored.remote_clients()[0].id;
    assert_eq!(
        restored.remote_client_endpoint(client_id).unwrap().base_url,
        url
    );
    restored.disconnect_remote(client_id).await.unwrap();
    assert!(restored.remote_clients().is_empty());
    assert!(
        restored
            .list()
            .await
            .iter()
            .all(|item| item.remote_url.is_none())
    );
    server.abort();
}
