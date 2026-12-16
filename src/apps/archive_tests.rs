//! 在线应用库快照和主库归档的真实管道/SQLite 验收。
use super::backend_tests::backend_fixture;
use super::*;
use sqlx::Connection;

#[tokio::test]
async fn online_snapshot_and_archive_preserve_application_database_without_stopping_backend() {
    let (_db, data, platform, _) = backend_fixture().await;
    let run = platform
        .backends
        .ensure(&platform, "test-backend")
        .await
        .unwrap();
    let snapshot = data.path().join("application.sqlite3");
    assert!(
        snapshot::snapshot(
            &platform.host.vfs.db,
            "test-backend",
            std::path::Path::new(&run.data_dir),
            &snapshot
        )
        .await
        .unwrap()
    );
    assert!(!run.caller.cancelled.is_cancelled());
    let mut connection = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&snapshot)
            .read_only(true),
    )
    .await
    .unwrap();
    let value: String = sqlx::query_scalar("SELECT value FROM fixture LIMIT 1")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(value, "在线快照测试");
    connection.close().await.unwrap();
    let main = data.path().join("main.sqlite3");
    platform
        .host
        .vfs
        .db
        .vacuum_into(main.to_str().unwrap())
        .await
        .unwrap();
    let package = data.path().join("backup.tar");
    archive::create(
        &platform.host.vfs.db,
        &platform.host.rt.env.db_path,
        &main,
        &package,
    )
    .await
    .unwrap();
    assert!(!run.caller.cancelled.is_cancelled());
    let extracted = tempfile::tempdir().unwrap();
    let host = extracted.path().join("host.db");
    let apps = extracted.path().join("apps");
    assert_eq!(
        archive::extract(&package, &host, &apps).await.unwrap(),
        archive::ArchiveKind::Full
    );
    assert!(apps.join("test-backend.sqlite3").is_file());
    let digest = archive::bundle_digest(&host, &apps).await.unwrap();
    let restored = crate::db::Db::open(host.to_str().unwrap()).await.unwrap();
    archive::restore_apps(&restored, host.to_str().unwrap(), Some(&apps))
        .await
        .unwrap();
    let database = extracted
        .path()
        .join("apps-v1/data/test-backend/state/app.sqlite3");
    let mut connection = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(database)
            .read_only(true),
    )
    .await
    .unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT value FROM fixture LIMIT 1")
            .fetch_one(&mut connection)
            .await
            .unwrap(),
        value
    );
    connection.close().await.unwrap();
    restored.close().await;
    // 应用库篡改必须使整份候选失效，不能只校验主库摘要。
    std::fs::write(apps.join("test-backend.sqlite3"), b"changed").unwrap();
    assert!(archive::bundle_digest(&host, &apps).await.is_err());
    assert!(!digest.is_empty());
    platform.backends.stop("test-backend").await.unwrap();
}

#[tokio::test]
async fn old_single_database_is_accepted_and_archive_links_are_rejected() {
    let (_db, data, platform, _) = backend_fixture().await;
    let main = data.path().join("old.db");
    platform
        .host
        .vfs
        .db
        .vacuum_into(main.to_str().unwrap())
        .await
        .unwrap();
    let output = data.path().join("output.db");
    assert_eq!(
        archive::extract(&main, &output, &data.path().join("empty-apps"))
            .await
            .unwrap(),
        archive::ArchiveKind::LegacyMain
    );
    let bad = data.path().join("bad.tar");
    let mut builder = tar::Builder::new(std::fs::File::create(&bad).unwrap());
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    header.set_mode(0o600);
    header.set_link_name("/outside").unwrap();
    header.set_cksum();
    builder
        .append_data(&mut header, "host.sqlite3", std::io::empty())
        .unwrap();
    builder.finish().unwrap();
    assert!(
        archive::extract(
            &bad,
            &data.path().join("rejected.db"),
            &data.path().join("rejected-apps")
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn plugin_archive_omits_host_and_restores_only_matching_applications() {
    let (_db, data, platform, _) = backend_fixture().await;
    let run = platform
        .backends
        .ensure(&platform, "test-backend")
        .await
        .unwrap();
    platform
        .kv_put(
            "test-backend",
            &run.caller.generation,
            "restore-value",
            tgdrive_contract::data::KvPutRequest {
                value: serde_json::json!({"version": 1}),
                condition: tgdrive_contract::data::KvCondition::Absent,
            },
        )
        .await
        .unwrap();
    let main = data.path().join("host.db");
    platform
        .host
        .vfs
        .db
        .vacuum_into(main.to_str().unwrap())
        .await
        .unwrap();
    let package = data.path().join("apps.tar");
    archive::create_apps(
        &platform.host.vfs.db,
        &platform.host.rt.env.db_path,
        &main,
        &package,
    )
    .await
    .unwrap();

    let extracted = tempfile::tempdir().unwrap();
    let candidate = extracted.path().join("host.db");
    std::fs::copy(&main, &candidate).unwrap();
    let apps = extracted.path().join("apps");
    assert_eq!(
        archive::extract(&package, &candidate, &apps).await.unwrap(),
        archive::ArchiveKind::Apps
    );
    archive::validate_apps_against_host(&candidate, &apps)
        .await
        .unwrap();
    let restored = crate::db::Db::open(candidate.to_str().unwrap())
        .await
        .unwrap();
    sqlx::query(
        "UPDATE app_kv SET value='null' WHERE app_id='test-backend' AND key='restore-value'",
    )
    .execute(&restored.pool)
    .await
    .unwrap();
    archive::restore_apps(&restored, candidate.to_str().unwrap(), Some(&apps))
        .await
        .unwrap();
    let value: String = sqlx::query_scalar(
        "SELECT value FROM app_kv WHERE app_id='test-backend' AND key='restore-value'",
    )
    .fetch_one(&restored.pool)
    .await
    .unwrap();
    assert_eq!(value, r#"{"version":1}"#);
    restored.close().await;
    platform.backends.stop("test-backend").await.unwrap();
}

#[tokio::test]
async fn main_archive_excludes_plugin_kv_and_preserves_matching_plugin_state_on_restore() {
    let (_db, data, platform, _) = backend_fixture().await;
    let run = platform
        .backends
        .ensure(&platform, "test-backend")
        .await
        .unwrap();
    platform
        .kv_put(
            "test-backend",
            &run.caller.generation,
            "keep-current",
            tgdrive_contract::data::KvPutRequest {
                value: serde_json::json!({"version": 2}),
                condition: tgdrive_contract::data::KvCondition::Absent,
            },
        )
        .await
        .unwrap();

    let main = data.path().join("main.db");
    platform
        .host
        .vfs
        .db
        .vacuum_into(main.to_str().unwrap())
        .await
        .unwrap();
    archive::scrub_main_snapshot(&main).await.unwrap();
    let package = data.path().join("main.tar");
    archive::create_main(&main, &package).await.unwrap();

    let extracted = tempfile::tempdir().unwrap();
    let candidate = extracted.path().join("candidate.db");
    let apps = extracted.path().join("archive");
    assert_eq!(
        archive::extract(&package, &candidate, &apps).await.unwrap(),
        archive::ArchiveKind::Main
    );
    let archived_db = crate::db::Db::open(candidate.to_str().unwrap())
        .await
        .unwrap();
    let archived_kv_count: i64 = sqlx::query_scalar("SELECT count(*) FROM app_kv")
        .fetch_one(&archived_db.pool)
        .await
        .unwrap();
    assert_eq!(archived_kv_count, 0);
    archived_db.close().await;

    archive::prepare_main_restore(&apps, &candidate, &platform.host.vfs.db)
        .await
        .unwrap();
    let restored = crate::db::Db::open(candidate.to_str().unwrap())
        .await
        .unwrap();
    let live_revisions = platform
        .host
        .vfs
        .db
        .backup_category_revisions()
        .await
        .unwrap();
    assert_eq!(
        restored.backup_category_revisions().await.unwrap().1,
        live_revisions.1,
        "主库恢复保留了当前插件变化基准"
    );
    archive::restore_apps(&restored, candidate.to_str().unwrap(), Some(&apps))
        .await
        .unwrap();
    let value: String = sqlx::query_scalar(
        "SELECT value FROM app_kv WHERE app_id='test-backend' AND key='keep-current'",
    )
    .fetch_one(&restored.pool)
    .await
    .unwrap();
    assert_eq!(value, r#"{"version":2}"#);
    let database = platform.data_root().join("test-backend/state/app.sqlite3");
    assert!(database.is_file(), "主库恢复保留匹配的插件业务库");
    restored.close().await;
    platform.backends.stop("test-backend").await.unwrap();
}
