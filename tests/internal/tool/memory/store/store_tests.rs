use super::*;

fn query(text: &str) -> crate::memory::MemoryRecallQuery {
    crate::memory::validate_memory_recall_query(&serde_json::json!({"query":text})).unwrap()
}

fn insert_memory(store: &MemoryStore, id: &str, title: &str, summary: &str, paths: &[&str]) {
    store
        .connect()
        .unwrap()
        .execute(
            "INSERT INTO memories(id,kind,title,summary,status,session_id,branch_id,
                source_ids_json,paths_json,created_at_ms,state)
                VALUES (?1,'diagnostic',?2,?3,'useful','s','main','[\"raw:2\"]',?4,1,'active')",
            params![id, title, summary, serde_json::to_string(paths).unwrap()],
        )
        .unwrap();
}

#[test]
fn recalls_memories_from_older_stores() {
    for version in [1, 2] {
        let root = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let workspace = project.path().canonicalize().unwrap();
        let project_key = format!(
            "{:x}",
            Sha256::digest(workspace.as_os_str().as_encoded_bytes())
        );
        let directory = root.path().join(project_key);
        std::fs::create_dir_all(&directory).unwrap();
        let connection = Connection::open(directory.join("memory.sqlite")).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE sources (
                    session_id TEXT PRIMARY KEY,
                    path TEXT NOT NULL,
                    cursor INTEGER NOT NULL,
                    retry_at_ms INTEGER NOT NULL DEFAULT 0,
                    last_error TEXT
                );
                CREATE TABLE memories (
                    id TEXT PRIMARY KEY,
                    kind TEXT NOT NULL,
                    title TEXT NOT NULL,
                    summary TEXT NOT NULL,
                    status TEXT NOT NULL,
                    session_id TEXT NOT NULL,
                    branch_id TEXT NOT NULL,
                    source_ids_json TEXT NOT NULL,
                    paths_json TEXT NOT NULL,
                    created_at_ms INTEGER NOT NULL,
                    state TEXT NOT NULL
                );
                INSERT INTO sources(session_id,path,cursor,last_error)
                    VALUES ('old','/missing/old.jsonl',1,'old error');
                INSERT INTO memories(id,kind,title,summary,status,session_id,branch_id,
                    source_ids_json,paths_json,created_at_ms,state)
                    VALUES ('memory:old:1:0','decision','旧记忆','正文','useful','old','main',
                    '[\"raw:1\"]','[]',1,'active');",
            )
            .unwrap();
        if version == 2 {
            connection
                .execute_batch(
                    "ALTER TABLE sources ADD COLUMN observed_sequence INTEGER NOT NULL DEFAULT 2;",
                )
                .unwrap();
        }
        connection
            .pragma_update(None, "user_version", version)
            .unwrap();
        drop(connection);

        let store = MemoryStore::open(root.path(), project.path()).unwrap();
        let memories = store.query(&query("旧记忆")).unwrap();
        assert_eq!(memories.len(), 1);
        assert_eq!(memories[0].session_id, "old");
        assert_eq!(memories[0].branch_id, "main");
        assert_eq!(memories[0].source_ids, ["raw:1"]);
        assert_eq!(memories[0].recall_count, 0);
        assert_eq!(memories[0].last_recalled_at, None);
        assert_eq!(memories[0].curated_at_ms, None);
        let status = store.status().unwrap();
        assert_eq!(status.state, "ready");
        assert_eq!(status.active_memories, 1);
        assert_eq!(status.tracked_sources, 1);
        assert_eq!(status.pending_sources, 0);
        assert_eq!(status.last_error, None);
    }
}

#[test]
fn recall_accounting_counts_each_returned_memory() {
    let root = tempfile::tempdir().unwrap();
    let store = MemoryStore::open(root.path(), root.path()).unwrap();
    insert_memory(
        &store,
        "memory:s:2:0",
        "缓存设计",
        "Use stable cache keys",
        &["src/cache.rs"],
    );
    let query = query("缓存");
    let hits = store.query(&query).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].recall_count, 0);
    let ids = vec![hits[0].id.clone()];
    store.record_recall(&ids).unwrap();
    let memories = store.query(&query).unwrap();
    assert_eq!(memories[0].recall_count, 1);
    assert!(memories[0].last_recalled_at.is_some());
    store.record_recall(&ids).unwrap();
    assert_eq!(store.query(&query).unwrap()[0].recall_count, 2);
}

#[test]
fn project_scope_restart_and_text_search_do_not_need_the_source_journal() {
    let root = tempfile::tempdir().unwrap();
    let project_a = tempfile::tempdir().unwrap();
    let project_b = tempfile::tempdir().unwrap();
    let store = MemoryStore::open(root.path(), project_a.path()).unwrap();
    insert_memory(
        &store,
        "memory:s:2:0",
        "缓存设计",
        "Use stable cache keys",
        &["src/cache.rs"],
    );
    store
        .connect()
        .unwrap()
        .execute_batch(
            "INSERT INTO sources(session_id,path,cursor,observed_sequence)
            VALUES ('s','/missing/s.jsonl',2,2);
         INSERT INTO memories(id,kind,title,summary,status,session_id,branch_id,
            source_ids_json,paths_json,created_at_ms,state)
            VALUES ('memory:s:1:0','decision','旧缓存','cache','useful','s','main',
            '[\"raw:1\"]','[]',1,'retired');",
        )
        .unwrap();
    let store = MemoryStore::open(root.path(), project_a.path()).unwrap();
    assert_eq!(store.status().unwrap().state, "ready");
    for text in ["缓存", "cache other", "src/cache.rs", "stable"] {
        assert_eq!(store.query(&query(text)).unwrap().len(), 1, "{text}");
    }
    assert!(store.query(&query("%' OR 1=1 --")).unwrap().is_empty());
    assert!(store.query(&query("，。！？")).unwrap().is_empty());
    let other = MemoryStore::open(root.path(), project_b.path()).unwrap();
    assert!(other.query(&query("缓存")).unwrap().is_empty());
    assert_eq!(other.status().unwrap().state, "missing");
}

#[test]
fn query_grams_expand_han_runs_and_keep_other_tokens() {
    assert_eq!(
        query_grams("记忆系统 store.rs"),
        ["记忆", "忆系", "系统", "store.rs"]
    );
    assert_eq!(query_grams("cache other"), ["cache", "other"]);
    assert_eq!(query_grams("记忆 记忆"), ["记忆"]);
    assert_eq!(
        query_grams("，stdio模式 spawn，"),
        ["stdio", "模式", "spawn"]
    );
    assert_eq!(
        query_grams("`src/a_b.rs` (foo::bar) /tmp/a.txt v1.2.3"),
        ["src/a_b.rs", "foo::bar", "/tmp/a.txt", "v1.2.3"]
    );
    assert_eq!(
        query_grams("!= foo! ? => foo::<T> @"),
        ["!=", "foo!", "?", "=>", "foo::<t>", "@"]
    );
    assert!(query_grams("，。！？").is_empty());
    assert!(query_grams(" \t\n").is_empty());
}

#[test]
fn chinese_sentences_recall_by_character_bigrams() {
    let root = tempfile::tempdir().unwrap();
    let store = MemoryStore::open(root.path(), root.path()).unwrap();
    insert_memory(
        &store,
        "memory:s:2:0",
        "记忆检索打分",
        "中文问句按二字组命中",
        &["src/tool/memory/store.rs"],
    );
    for text in ["记忆检索的打分是怎么做的", "打分是怎么算出来的"] {
        let hits = store.query(&query(text)).unwrap();
        assert_eq!(hits.len(), 1, "{text}");
        assert_eq!(hits[0].title, "记忆检索打分");
    }
}

#[test]
fn rare_grams_outrank_common_ones() {
    let root = tempfile::tempdir().unwrap();
    let store = MemoryStore::open(root.path(), root.path()).unwrap();
    for ordinal in 0..4 {
        insert_memory(
            &store,
            &format!("memory:common:2:{ordinal}"),
            &format!("缓存策略 {ordinal}"),
            "无关内容",
            &["资料/检索"],
        );
    }
    insert_memory(&store, "memory:rare:2:0", "打分标准", "无关内容", &[]);
    let hits = store.query(&query("检索打分")).unwrap();
    assert_eq!(hits.len(), 5);
    assert_eq!(hits[0].title, "打分标准");
}
