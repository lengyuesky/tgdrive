//! 定期维护任务：回收站清理、断点续传残留清理与多渠道数据库备份。

use crate::db::now_ts;
use crate::error::AppResult;
use crate::settings::Runtime;
use crate::vfs::Vfs;
use std::sync::Arc;
use std::time::Duration;

const TICK: Duration = Duration::from_secs(30 * 60);
const UPLOAD_SESSION_KEEP_SECS: i64 = 7 * 86_400;

async fn record_log(vfs: &Vfs, level: &str, category: &str, message: &str) {
    if let Err(error) = vfs.db.append_backend_log(level, category, message).await {
        tracing::warn!("记录维护日志失败: {error}");
    }
}

pub async fn run(vfs: Vfs, runtime: Arc<Runtime>, task: crate::tasks::TaskReporter) {
    loop {
        if task.is_cancelled() {
            return;
        }
        task.heartbeat();
        match tick(&vfs, &runtime).await {
            Ok(()) => task.clear_error(),
            Err(error) => {
                task.report_error(&error.to_string());
                tracing::warn!("维护任务出错（下轮重试）：{error}");
                record_log(
                    &vfs,
                    "error",
                    "维护",
                    &format!("维护任务失败，下轮重试：{error}"),
                )
                .await;
            }
        }
        if !task.sleep(TICK).await {
            return;
        }
    }
}

async fn tick(vfs: &Vfs, runtime: &Runtime) -> AppResult<()> {
    if vfs.db.background_blocked() {
        return Ok(());
    }
    vfs.uploader.process_pending_deletes();
    vfs.db.cleanup_upload_receipts().await?;
    crate::apps::restore::prune_changes(&vfs.db).await?;
    let extras = crate::extras::load(&vfs.db).await?;

    let abandoned = vfs
        .db
        .cleanup_expired_upload_sessions(now_ts() - UPLOAD_SESSION_KEEP_SECS)
        .await?;
    if !abandoned.is_empty() {
        tracing::info!("清理过期断点续传任务：释放 {} 条消息", abandoned.len());
        record_log(
            vfs,
            "info",
            "维护",
            &format!("清理过期断点续传任务：释放 {} 条消息", abandoned.len()),
        )
        .await;
        vfs.uploader.delete_messages_best_effort(abandoned);
    }

    if extras.trash_retention_days > 0 {
        let freed = vfs
            .db
            .trash_purge_expired(extras.trash_retention_days)
            .await?;
        if !freed.is_empty() {
            tracing::info!("回收站超期清理：释放 {} 条消息", freed.len());
            record_log(
                vfs,
                "info",
                "维护",
                &format!("回收站超期清理：释放 {} 条消息", freed.len()),
            )
            .await;
            // 清理的是回收站里本就不可见的节点：可见树没有变化，不广播文件事件。
            vfs.uploader.delete_messages_best_effort(freed);
        }
    }

    if let Some(outcome) = crate::backup::automatic_if_due(vfs, runtime, &extras).await? {
        tracing::info!(
            file = %outcome.name,
            destinations = outcome.succeeded,
            "数据库自动备份完成"
        );
        let level = if outcome.failed > 0 { "warn" } else { "info" };
        record_log(
            vfs,
            level,
            "备份",
            &format!(
                "数据库自动备份{}：{}，成功 {} 个渠道，失败 {} 个",
                if outcome.failed > 0 {
                    "部分完成"
                } else {
                    "完成"
                },
                outcome.name,
                outcome.succeeded,
                outcome.failed
            ),
        )
        .await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Auth;
    use crate::config::Config;
    use crate::db::{BackendLogFilter, Db, ROOT_ID};
    use crate::engine::upload::{UploadKnobs, Uploader};
    use crate::error::AppError;
    use crate::settings::RuntimeCfg;
    use crate::telegram::{ByteReader, TgApi, TgMessage, TgRegistry, UploadBody};

    // 自动备份使用进程级 try_lock；真正投递备份的维护测试须串行。
    static BACKUP_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// 默认只删除消息；备份回归可显式收集本地快照，不访问网络或 Telegram。
    #[derive(Default)]
    struct DeleteOnlyTg {
        deleted: std::sync::Mutex<Vec<i64>>,
        backups: std::sync::Mutex<Vec<Vec<u8>>>,
        backup_names: std::sync::Mutex<Vec<String>>,
        allow_backup: bool,
    }

    #[async_trait::async_trait]
    impl TgApi for DeleteOnlyTg {
        async fn send_document(
            &self,
            file_name: &str,
            _: Option<String>,
            _: Option<&bytes::Bytes>,
            body: &UploadBody,
        ) -> AppResult<TgMessage> {
            if !self.allow_backup {
                return Err(AppError::Telegram("维护测试不上传".into()));
            }
            let bytes = match body {
                UploadBody::Memory(bytes) => bytes.to_vec(),
                UploadBody::TempFile { file, .. } => std::fs::read(file.path())?,
            };
            assert_eq!(bytes.len() as u64, body.len());
            let mut backups = self.backups.lock().unwrap();
            backups.push(bytes);
            self.backup_names.lock().unwrap().push(file_name.to_owned());
            Ok(TgMessage {
                message_id: backups.len() as i64,
                file_id: format!("backup-{}", backups.len()),
                thumbnail_file_id: None,
            })
        }
        async fn delete_message(&self, message_id: i64) -> AppResult<()> {
            self.deleted.lock().unwrap().push(message_id);
            Ok(())
        }
        async fn get_me(&self) -> AppResult<String> {
            Ok("mock".into())
        }
        async fn open_chunk_stream(
            &self,
            _: &str,
            _: i64,
            _: u64,
            _: u64,
        ) -> AppResult<ByteReader> {
            Err(AppError::NotFound)
        }
    }

    struct Fixture {
        vfs: Vfs,
        runtime: Arc<Runtime>,
        target: i64,
        tg: Arc<DeleteOnlyTg>,
        /// 直连同一个 SQLite 文件，用于把时间戳改到过去以模拟“超期”。
        raw: sqlx::SqlitePool,
        _dir: tempfile::TempDir,
    }

    async fn fixture() -> Fixture {
        fixture_with_backups(false).await
    }

    async fn fixture_with_backups(allow_backup: bool) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hk.db");
        let db_path = path.to_str().unwrap().to_string();
        let db = Db::open(&db_path).await.unwrap();
        let env = Arc::new(Config {
            proxy: crate::proxy::ProxyConfig::default(),
            listen: "127.0.0.1:0".parse().unwrap(),
            bot_token: if allow_backup { "1:hk" } else { "" }.into(),
            upload_bot_tokens: vec![],
            chat_id: if allow_backup { "-1" } else { "" }.into(),
            api_base: "https://api.example.invalid".into(),
            chunk_size: 1024 * 1024,
            upload_concurrency: 1,
            download_concurrency: crate::config::DEFAULT_DOWNLOAD_CONCURRENCY,
            db_path: db_path.clone(),
            tmp_dir: dir.path().into(),
            local_data_root: dir.path().into(),
            username: "hk-test".into(),
            password: "hk-test-only".into(),
            secret: None,
            cookie_secure: false,
            trusted_proxies: Vec::new(),
            telegram_api_id: String::new(),
            telegram_api_hash: String::new(),
            send_video: false,
        });
        let mut cfg = RuntimeCfg::load(&db, &env).await.unwrap();
        let target = db
            .ensure_storage_target("https://api.example.invalid", "1:hk", "-1")
            .await
            .unwrap()
            .id;
        if allow_backup {
            cfg.storage_target_id = Some(target);
        }
        let tg_api = Arc::new(DeleteOnlyTg {
            allow_backup,
            ..Default::default()
        });
        let tg = Arc::new(TgRegistry::with_client(target, tg_api.clone()));
        let knobs = Arc::new(UploadKnobs::new(1024 * 1024, env.tmp_dir.clone(), 1, false));
        let uploader = Uploader::new(tg.clone(), db.clone(), knobs.clone(), 1024 * 1024);
        let auth = Arc::new(
            Auth::init(&env.username, &env.password, None, false, &db)
                .await
                .unwrap(),
        );
        let runtime = Arc::new(Runtime::new(db.clone(), env, cfg, tg.clone(), knobs, auth));
        let raw = sqlx::SqlitePool::connect(&format!("sqlite://{db_path}"))
            .await
            .unwrap();
        Fixture {
            vfs: Vfs { db, tg, uploader },
            runtime,
            target,
            tg: tg_api,
            raw,
            _dir: dir,
        }
    }

    impl Fixture {
        /// 建一个就绪文件，单块，消息号为 message_id。
        async fn file(&self, name: &str, message_id: i64) -> i64 {
            let db = &self.vfs.db;
            let id = db.create_uploading(ROOT_ID, name).await.unwrap();
            db.add_chunk(
                id,
                0,
                4,
                &format!("f{message_id}"),
                message_id,
                self.target,
                None,
            )
            .await
            .unwrap();
            db.finalize_upload(id, 4, None).await.unwrap();
            id
        }

        async fn logs(&self) -> Vec<String> {
            self.vfs
                .db
                .backend_logs(100, None, &BackendLogFilter::default())
                .await
                .unwrap()
                .0
                .into_iter()
                .map(|log| format!("{}|{}|{}", log.level, log.category, log.message))
                .collect()
        }
    }

    #[tokio::test]
    async fn tick_purges_only_expired_trash_and_queues_message_deletes() {
        let f = fixture().await;
        let old = f.file("old.bin", 50).await;
        let fresh = f.file("fresh.bin", 51).await;
        f.vfs.delete("/old.bin").await.unwrap();
        f.vfs.delete("/fresh.bin").await.unwrap();
        f.vfs
            .db
            .setting_set("extra.trash_retention_days", "1")
            .await
            .unwrap();
        sqlx::query("UPDATE trash SET trashed_at = trashed_at - 2 * 86400 WHERE node_id = ?")
            .bind(old)
            .execute(&f.raw)
            .await
            .unwrap();
        let pending_before = f.vfs.db.pending_delete_count().await.unwrap();

        tick(&f.vfs, &f.runtime).await.unwrap();

        let trash = f.vfs.db.trash_list().await.unwrap();
        assert_eq!(trash.len(), 1);
        assert_eq!(trash[0].0.id, fresh);
        assert!(matches!(f.vfs.db.node(old).await, Err(AppError::NotFound)));
        // 默认手动清理模式：消息进入持久化删除队列，等待管理员执行。
        assert_eq!(
            f.vfs.db.pending_delete_count().await.unwrap(),
            pending_before + 1
        );
        assert!(
            f.logs()
                .await
                .iter()
                .any(|l| l == "info|维护|回收站超期清理：释放 1 条消息")
        );
    }

    #[tokio::test]
    async fn tick_keeps_trash_forever_when_retention_disabled() {
        let f = fixture().await;
        let id = f.file("keep.bin", 60).await;
        f.vfs.delete("/keep.bin").await.unwrap();
        f.vfs
            .db
            .setting_set("extra.trash_retention_days", "0")
            .await
            .unwrap();
        sqlx::query("UPDATE trash SET trashed_at = 0")
            .execute(&f.raw)
            .await
            .unwrap();

        tick(&f.vfs, &f.runtime).await.unwrap();

        assert_eq!(f.vfs.db.trash_list().await.unwrap()[0].0.id, id);
        assert!(f.logs().await.iter().all(|l| !l.contains("回收站超期清理")));
    }

    #[tokio::test]
    async fn tick_rolls_back_stale_resumable_uploads_but_keeps_recent_ones() {
        let f = fixture().await;
        let sha = "a".repeat(64);
        let stale = f
            .vfs
            .db
            .create_upload_session(ROOT_ID, "stale.bin", "/stale.bin", 8, &sha, 4, f.target)
            .await
            .unwrap();
        f.vfs
            .db
            .add_chunk(stale.session.node_id, 0, 4, "s0", 70, f.target, None)
            .await
            .unwrap();
        let recent = f
            .vfs
            .db
            .create_upload_session(ROOT_ID, "recent.bin", "/recent.bin", 8, &sha, 4, f.target)
            .await
            .unwrap();
        sqlx::query("UPDATE upload_sessions SET updated_at = updated_at - 8 * 86400 WHERE id = ?")
            .bind(&stale.session.id)
            .execute(&f.raw)
            .await
            .unwrap();

        tick(&f.vfs, &f.runtime).await.unwrap();

        let sessions: Vec<String> = f
            .vfs
            .db
            .upload_sessions()
            .await
            .unwrap()
            .into_iter()
            .map(|s| s.session.id)
            .collect();
        assert_eq!(sessions, [recent.session.id]);
        assert!(matches!(
            f.vfs.db.node(stale.session.node_id).await,
            Err(AppError::NotFound)
        ));
        assert!(
            f.logs()
                .await
                .iter()
                .any(|l| l == "info|维护|清理过期断点续传任务：释放 1 条消息")
        );
    }

    #[tokio::test]
    async fn tick_is_quiet_when_nothing_to_do() {
        let f = fixture().await;
        f.file("live.bin", 80).await;
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert!(f.logs().await.is_empty());
        assert_eq!(f.vfs.db.pending_delete_count().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn auto_backup_without_channels_fails_tick_and_run_reports_it() {
        let f = fixture().await;
        f.vfs
            .db
            .setting_set("extra.backup_auto", "1")
            .await
            .unwrap();
        f.vfs
            .db
            .setting_set("extra.backup_telegram_enabled", "0")
            .await
            .unwrap();
        let error = tick(&f.vfs, &f.runtime).await.unwrap_err();
        assert!(matches!(error, AppError::BadRequest(_)), "{error}");

        // 循环体把错误写入任务状态与后台日志，并继续等待下一轮而不是退出。
        let tasks = crate::tasks::TaskManager::new();
        let (vfs, runtime) = (f.vfs.clone(), f.runtime.clone());
        tasks.supervise("housekeeping", move |reporter| {
            run(vfs.clone(), runtime.clone(), reporter)
        });
        let mut reported = None;
        for _ in 0..200 {
            reported = tasks
                .snapshots()
                .into_iter()
                .find(|s| s.name == "housekeeping")
                .and_then(|s| s.last_error);
            // report_error 先于异步落库；不能在日志事务完成前 cancel worker。
            if reported.is_some()
                && f.logs()
                    .await
                    .iter()
                    .any(|l| l.starts_with("error|维护|维护任务失败，下轮重试"))
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        tasks.cancel();
        assert!(reported.unwrap().contains("没有启用任何备份渠道"));
        let snapshot = tasks
            .snapshots()
            .into_iter()
            .find(|s| s.name == "housekeeping")
            .unwrap();
        assert_eq!(snapshot.restarts, 0);
        assert!(
            f.logs()
                .await
                .iter()
                .any(|l| l.starts_with("error|维护|维护任务失败，下轮重试"))
        );
    }

    /// 本地 mock S3：记录每次 PUT 的对象名，验证只上传变化类别。
    async fn mock_s3_server() -> (
        String,
        std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        tokio::task::JoinHandle<()>,
    ) {
        use axum::body::to_bytes;
        use axum::extract::Request;
        use axum::http::StatusCode;
        let puts = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let state = puts.clone();
        let app = axum::Router::new().fallback(move |request: Request| {
            let state = state.clone();
            async move {
                let (parts, body) = request.into_parts();
                let _ = to_bytes(body, usize::MAX).await.unwrap();
                if parts.method == axum::http::Method::PUT {
                    state.lock().unwrap().push(parts.uri.path().to_owned());
                }
                StatusCode::OK
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{address}"), puts, task)
    }

    async fn enable_auto_backup(f: &Fixture, s3_endpoint: &str) {
        // 只用 S3 渠道验证，显式关闭默认开启的 Telegram 渠道（测试环境未配置存储）。
        f.vfs
            .db
            .setting_set("extra.backup_telegram_enabled", "0")
            .await
            .unwrap();
        f.vfs
            .db
            .setting_set("extra.backup_auto", "1")
            .await
            .unwrap();
        f.vfs
            .db
            .setting_set("extra.backup_s3_enabled", "1")
            .await
            .unwrap();
        f.vfs
            .db
            .setting_set("extra.backup_s3_endpoint", s3_endpoint)
            .await
            .unwrap();
        f.vfs
            .db
            .setting_set("extra.backup_s3_bucket", "backup-bucket")
            .await
            .unwrap();
        f.vfs
            .db
            .setting_set("extra.backup_s3_access_key", "AKIDEXAMPLE")
            .await
            .unwrap();
        f.vfs
            .db
            .setting_set("extra.backup_s3_secret_key", "secret")
            .await
            .unwrap();
    }

    /// 把 S3 两个类别的上次成功时间改到 25 小时前，模拟「该投递了」。
    async fn expire_s3_last_ts(f: &Fixture) {
        let expired = (crate::db::now_ts() - 25 * 3600).to_string();
        for key in [
            "extra.backup_s3_main_last_ts",
            "extra.backup_s3_apps_last_ts",
        ] {
            sqlx::query(
                "INSERT INTO settings (k,v) VALUES (?,?) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
            )
            .bind(key)
            .bind(&expired)
            .execute(&f.raw)
            .await
            .unwrap();
        }
    }

    async fn expire_telegram_category_times(db: &Db) {
        let expired = (now_ts() - 25 * 3600).to_string();
        for key in [
            "extra.backup_telegram_main_last_ts",
            "extra.backup_telegram_apps_last_ts",
        ] {
            db.setting_set(key, &expired).await.unwrap();
        }
    }

    #[tokio::test]
    async fn auto_backup_uploads_only_the_changed_category() {
        let _guard = BACKUP_TEST_LOCK.lock().await;
        let f = fixture().await;
        let (endpoint, puts, server) = mock_s3_server().await;
        enable_auto_backup(&f, &endpoint).await;

        // 首次：主库和插件数据类别都没有基准，各上传一份。
        expire_s3_last_ts(&f).await;
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(puts.lock().unwrap().len(), 2);
        let stored = f
            .vfs
            .db
            .setting_get("extra.backup_s3_main_revision")
            .await
            .unwrap();
        assert!(stored.is_some(), "成功后应记录修订号基准");
        assert!(
            puts.lock()
                .unwrap()
                .iter()
                .any(|path| path.contains("host-backup"))
        );
        assert!(
            puts.lock()
                .unwrap()
                .iter()
                .any(|path| path.contains("apps-backup"))
        );

        // 数据无变化：同样到期，但基准一致，本轮跳过。
        let logs_before = f.logs().await;
        expire_s3_last_ts(&f).await;
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(puts.lock().unwrap().len(), 2, "数据库无变化时不应重复投递");
        assert_eq!(f.logs().await, logs_before, "跳过的轮次不应新增备份日志");

        // 数据变化（新建目录）：基准失效，恢复投递并更新基准。
        expire_s3_last_ts(&f).await;
        f.vfs.mkdir("/新目录").await.unwrap();
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(puts.lock().unwrap().len(), 3);
        assert!(puts.lock().unwrap().last().unwrap().contains("host-backup"));
        let after = f.vfs.db.backup_category_revisions().await.unwrap().0;
        let stored = f
            .vfs
            .db
            .setting_get("extra.backup_s3_main_revision")
            .await
            .unwrap()
            .unwrap();
        let baseline: i64 = serde_json::from_str(&stored).unwrap();
        assert_eq!(baseline, after, "变化后应把基准更新到最新修订号");

        // 主库类别无基准时必须先上传主库归档。
        f.vfs
            .db
            .setting_del("extra.backup_s3_main_revision")
            .await
            .unwrap();
        expire_s3_last_ts(&f).await;
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(
            puts.lock().unwrap().len(),
            4,
            "主库基准缺失时必须投递主库归档"
        );
        server.abort();
    }

    #[tokio::test]
    async fn auto_backup_skips_unchanged_application_database_and_detects_wal_writes() {
        use crate::apps::backend_system;
        use sqlx::Connection;

        let _guard = BACKUP_TEST_LOCK.lock().await;
        let f = fixture_with_backups(true).await;
        let db = &f.vfs.db;
        db.setting_set("extra.backup_auto", "1").await.unwrap();

        // 只创建本地应用库，不启动应用后端，也不连接任何远端服务。
        let identity = backend_system::identity(db, "backup-app").await.unwrap();
        let app_dir = backend_system::prepare_layout(
            &f._dir.path().join("apps-v1/data"),
            "backup-app",
            identity,
        )
        .unwrap();
        let app_path = app_dir.join("state/app.sqlite3");
        let mut app = sqlx::SqliteConnection::connect_with(
            &sqlx::sqlite::SqliteConnectOptions::new()
                .filename(&app_path)
                .create_if_missing(true)
                .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
                .pragma("wal_autocheckpoint", "0"),
        )
        .await
        .unwrap();
        sqlx::query("CREATE TABLE fixture (value TEXT NOT NULL)")
            .execute(&mut app)
            .await
            .unwrap();
        sqlx::query("INSERT INTO fixture VALUES ('original')")
            .execute(&mut app)
            .await
            .unwrap();
        let stable_identity = backend_system::identity(db, "stable-app").await.unwrap();
        let stable_dir = backend_system::prepare_layout(
            &f._dir.path().join("apps-v1/data"),
            "stable-app",
            stable_identity,
        )
        .unwrap();
        let mut stable = sqlx::SqliteConnection::connect_with(
            &sqlx::sqlite::SqliteConnectOptions::new()
                .filename(stable_dir.join("state/app.sqlite3"))
                .create_if_missing(true),
        )
        .await
        .unwrap();
        sqlx::query("CREATE TABLE fixture (value TEXT NOT NULL)")
            .execute(&mut stable)
            .await
            .unwrap();
        stable.close().await.unwrap();
        let revision = db.data_revision().await.unwrap();
        let main_revision = db.backup_category_revisions().await.unwrap().0;

        // 首次必须分别拿到主库和插件数据归档；投递替身只读取本地临时文件。
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(f.tg.backups.lock().unwrap().len(), 2);
        {
            let names = f.tg.backup_names.lock().unwrap();
            assert!(
                names
                    .iter()
                    .any(|name| name.starts_with("tgdrive-host-backup-"))
            );
            assert!(
                names
                    .iter()
                    .any(|name| name.starts_with("tgdrive-apps-backup-"))
            );
        }
        assert_eq!(db.data_revision().await.unwrap(), revision);
        assert!(f.logs().await.iter().any(|log| log.contains("无可比基准")));

        // 无新增文件，仅有收件、会话和维护日志变化，24 小时后应跳过。
        for key in [
            "extra.inbox_offset.1",
            "mtproto.session.1",
            "extra.seen_chats",
        ] {
            db.setting_set(key, "runtime noise").await.unwrap();
        }
        db.append_backend_log("info", "维护", "没有新增文件")
            .await
            .unwrap();
        expire_telegram_category_times(db).await;
        let logs_before = f.logs().await;
        assert_eq!(db.data_revision().await.unwrap(), revision);
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(
            f.tg.backups.lock().unwrap().len(),
            2,
            "应用库存在但内容未变时不应重复备份"
        );
        assert_eq!(f.logs().await, logs_before);

        // 基准保存在 SQLite，重新开库后仍能跳过，不依赖内存状态。
        let mut reopened = f.vfs.clone();
        reopened.db = Db::open(&f.runtime.env.db_path).await.unwrap();
        tick(&reopened, &f.runtime).await.unwrap();
        assert_eq!(f.tg.backups.lock().unwrap().len(), 2);
        reopened.db.close().await;

        // 应用的真实写入只落在 WAL；主库修订和应用 .sqlite3 文件均未变。
        let main_bytes = std::fs::read(&app_path).unwrap();
        sqlx::query("UPDATE fixture SET value = 'changed in WAL'")
            .execute(&mut app)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&app_path).unwrap(), main_bytes);
        assert_eq!(db.data_revision().await.unwrap(), revision);
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(
            f.tg.backups.lock().unwrap().len(),
            3,
            "插件数据变化时只需上传插件归档"
        );
        assert!(
            f.tg.backup_names
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .starts_with("tgdrive-apps-backup-")
        );
        let logs = f.logs().await;
        let reason = logs
            .iter()
            .find(|log| log.contains("插件数据摘要变化"))
            .unwrap();
        assert!(reason.contains("插件数据摘要变化：backup-app"), "{reason}");
        assert!(reason.contains("插件数据·Telegram 频道"), "{reason}");
        assert!(!reason.contains("stable-app"), "{reason}");

        // 成功后以实际快照更新基准，下一天再次无变化则继续跳过。
        expire_telegram_category_times(db).await;
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(f.tg.backups.lock().unwrap().len(), 3);
        app.close().await.unwrap();

        // 关闭连接触发 WAL checkpoint 不改变业务内容，不应误判为新的变化。
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(f.tg.backups.lock().unwrap().len(), 3);

        // 主库未变时，应用库从存在到缺失、再出现也必须分别更新备份。
        let saved = app_dir.join("saved.sqlite3");
        std::fs::rename(&app_path, &saved).unwrap();
        expire_telegram_category_times(db).await;
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(f.tg.backups.lock().unwrap().len(), 4);
        expire_telegram_category_times(db).await;
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(f.tg.backups.lock().unwrap().len(), 4);
        std::fs::rename(&saved, &app_path).unwrap();
        expire_telegram_category_times(db).await;
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(f.tg.backups.lock().unwrap().len(), 5);
        assert_eq!(db.data_revision().await.unwrap(), revision);

        expire_telegram_category_times(db).await;
        f.vfs.mkdir("/host-change").await.unwrap();
        let after = db.backup_category_revisions().await.unwrap().0;
        tick(&f.vfs, &f.runtime).await.unwrap();
        assert_eq!(f.tg.backups.lock().unwrap().len(), 6);
        assert!(
            f.tg.backup_names
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .starts_with("tgdrive-host-backup-")
        );
        assert!(
            f.logs().await.iter().any(|log| {
                log.ends_with(&format!("主库 revision {main_revision} → {after}"))
            })
        );
    }

    #[tokio::test]
    async fn maintenance_reclaims_uploads_and_trash_and_backs_up() {
        let _guard = BACKUP_TEST_LOCK.lock().await;
        let f = fixture().await;
        let old = f.file("old.bin", 90).await;
        f.vfs.delete("/old.bin").await.unwrap();
        f.vfs
            .db
            .setting_set("extra.trash_retention_days", "1")
            .await
            .unwrap();
        sqlx::query("UPDATE trash SET trashed_at = 0 WHERE node_id = ?")
            .bind(old)
            .execute(&f.raw)
            .await
            .unwrap();
        let stale = f
            .vfs
            .db
            .create_upload_session(
                ROOT_ID,
                "stale.bin",
                "/stale.bin",
                8,
                &"a".repeat(64),
                4,
                f.target,
            )
            .await
            .unwrap();
        f.vfs
            .db
            .add_chunk(stale.session.node_id, 0, 4, "s0", 91, f.target, None)
            .await
            .unwrap();
        sqlx::query("UPDATE upload_sessions SET updated_at = 0 WHERE id = ?")
            .bind(&stale.session.id)
            .execute(&f.raw)
            .await
            .unwrap();
        let (endpoint, puts, server) = mock_s3_server().await;
        enable_auto_backup(&f, &endpoint).await;
        expire_s3_last_ts(&f).await;

        tick(&f.vfs, &f.runtime).await.unwrap();
        server.abort();
        assert!(f.vfs.db.upload_sessions().await.unwrap().is_empty());
        assert!(f.vfs.db.trash_list().await.unwrap().is_empty());
        assert!(matches!(f.vfs.db.node(old).await, Err(AppError::NotFound)));
        assert_eq!(
            puts.lock().unwrap().len(),
            2,
            "维护后应分别投递主库与插件数据备份"
        );
        let logs = f.logs().await;
        assert!(logs.iter().any(|log| log.contains("清理过期断点续传任务")));
        assert!(logs.iter().any(|log| log.contains("回收站超期清理")));
        assert!(logs.iter().any(|log| log.contains("数据库自动备份完成")));
    }
}
