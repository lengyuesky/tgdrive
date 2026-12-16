//! 备份归档只包含主库和固定应用库；路径、长度、摘要及数据库分别校验。
use super::backend_system as system;
use super::{PlatformError, PlatformResult};
use crate::db::Db;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use tgdrive_contract::{ByteCount, error_code, validation::*};

const MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_APPS: usize = 4096;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Blob {
    size: ByteCount,
    sha256: String,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DatabaseDigests {
    pub digest: Option<String>,
    pub apps: BTreeMap<String, Option<Blob>>,
    #[serde(default)]
    pub kv: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ArchiveCategory {
    #[default]
    Full,
    Main,
    Apps,
}

#[derive(Clone, Serialize, Deserialize)]
struct Manifest {
    format: u32,
    #[serde(default)]
    category: ArchiveCategory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    host: Option<Blob>,
    apps: BTreeMap<String, Option<Blob>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kv: Option<Blob>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    kv_apps: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    app_contexts: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArchiveKind {
    LegacyMain,
    Main,
    Full,
    Apps,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, sqlx::FromRow)]
struct KvRecord {
    app_id: String,
    key: String,
    value: String,
    revision: String,
    updated_at: i64,
    bytes: i64,
}
fn failure() -> PlatformError {
    PlatformError::new(
        error_code::STORAGE_UNAVAILABLE,
        "备份归档或应用数据库校验失败",
    )
}
fn data_root(path: &str) -> PathBuf {
    let path = Path::new(path);
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = if parent.is_absolute() {
        parent.to_owned()
    } else {
        std::env::current_dir()
            .expect("宿主目录可读取")
            .join(parent)
    };
    parent.join("apps-v1/data")
}
async fn blob(path: &Path) -> PlatformResult<Blob> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path).await?;
    let mut sha = Sha256::new();
    let mut size = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        size += read as u64;
        if size > MAX_BYTES {
            return Err(failure());
        }
        sha.update(&buffer[..read]);
    }
    Ok(Blob {
        size: size.into(),
        sha256: crate::engine::upload::to_hex(&sha.finalize()),
    })
}
fn apps_digest(
    apps: &BTreeMap<String, Option<Blob>>,
    kv: &BTreeMap<String, String>,
) -> PlatformResult<DatabaseDigests> {
    // 应用库、KV 和命名空间都纳入摘要，新增、删除或修改任一应用数据都会触发应用备份。
    let digest = if apps.is_empty() && kv.is_empty() {
        None
    } else {
        Some(crate::engine::upload::to_hex(&Sha256::digest(
            serde_json::to_vec(&(apps, kv))?,
        )))
    };
    Ok(DatabaseDigests {
        digest,
        apps: apps.clone(),
        kv: kv.clone(),
    })
}
async fn snapshot_database(
    db: &Db,
    db_path: &str,
    id: &str,
    destination: &Path,
) -> PlatformResult<Option<Blob>> {
    if super::snapshot::snapshot(db, id, &data_root(db_path).join(id), destination).await? {
        Ok(Some(blob(destination).await?))
    } else {
        Ok(None)
    }
}
/// 比较在线应用库的一致快照；不能裸读 .sqlite3，否则会漏掉尚未 checkpoint 的 WAL。
/// 与实际归档共用摘要规则，基准只代表已经成功投递的应用数据。
pub(crate) async fn database_digest(db: &Db, db_path: &str) -> PlatformResult<DatabaseDigests> {
    let staging = tempfile::tempdir()?;
    let main = staging.path().join("host.sqlite3");
    let mut connection = db.pool.acquire().await?;
    sqlx::query("VACUUM INTO ?")
        .bind(main.to_string_lossy().as_ref())
        .execute(&mut *connection)
        .await?;
    drop(connection);
    let snapshot = staging.path().join("apps");
    snapshot_apps(db, db_path, &main, &snapshot).await?;
    let manifest: Manifest =
        serde_json::from_slice(&std::fs::read(snapshot.join("manifest.json"))?)?;
    apps_digest(&manifest.apps, &manifest.kv_apps)
}
async fn namespaces(main: &Path) -> PlatformResult<BTreeSet<String>> {
    use sqlx::Connection;
    let mut connection = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(main)
            .read_only(true)
            .pragma("trusted_schema", "OFF"),
    )
    .await?;
    let mut ids = BTreeSet::new();
    let rows: Vec<String> = sqlx::query_scalar("SELECT id FROM app_installations WHERE json_type(manifest,'$.backend')='object' UNION SELECT app_id FROM app_runtime_identities").fetch_all(&mut connection).await?;
    connection.close().await?;
    for id in rows {
        if !valid_app_id(&id) {
            return Err(failure());
        }
        ids.insert(id);
    }
    if ids.len() > MAX_APPS {
        return Err(failure());
    }
    Ok(ids)
}

async fn current_app_contexts(main: &Path) -> PlatformResult<BTreeMap<String, String>> {
    use sqlx::Connection;
    let mut connection = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(main)
            .read_only(true)
            .pragma("trusted_schema", "OFF"),
    )
    .await?;
    let install_rows: Vec<(String, String, String, String)> =
        sqlx::query_as("SELECT id,manifest,target,package_sha256 FROM app_installations")
            .fetch_all(&mut connection)
            .await?;
    connection.close().await?;

    let installs = install_rows
        .into_iter()
        .map(|(id, manifest, target, package_sha256)| (id, (manifest, target, package_sha256)))
        .collect::<BTreeMap<_, _>>();
    let ids = namespaces(main).await?;
    if ids.len() > MAX_APPS {
        return Err(failure());
    }
    ids.into_iter()
        .map(|id| {
            let context = match installs.get(&id) {
                Some(install) => serde_json::to_vec(install)?,
                None => b"app-state-without-install-record".to_vec(),
            };
            Ok((id, crate::engine::upload::to_hex(&Sha256::digest(context))))
        })
        .collect()
}

/// 各数据库各自一致，安装轮次变化则拒绝本轮，而不是配对不同版本的应用 schema。
pub(crate) async fn snapshot_apps(
    db: &Db,
    db_path: &str,
    main: &Path,
    output: &Path,
) -> PlatformResult<()> {
    tokio::fs::create_dir_all(output).await?;
    use sqlx::Connection;
    let mut snapshot_connection = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(main)
            .read_only(true)
            .pragma("trusted_schema", "OFF"),
    )
    .await?;
    let installs: Vec<(String, String, String, String, String)> = sqlx::query_as(
        "SELECT id,generation,manifest,target,package_sha256 FROM app_installations",
    )
    .fetch_all(&mut snapshot_connection)
    .await?;
    snapshot_connection.close().await?;
    let installs = installs
        .into_iter()
        .map(|(id, generation, manifest, target, package_sha256)| {
            (id, (generation, manifest, target, package_sha256))
        })
        .collect::<BTreeMap<_, _>>();
    let mut apps = BTreeMap::new();
    let namespace_ids = namespaces(main).await?;
    for id in &namespace_ids {
        let before: Option<String> =
            sqlx::query_scalar("SELECT generation FROM app_installations WHERE id=?")
                .bind(id)
                .fetch_optional(&db.pool)
                .await?;
        if before.as_ref() != installs.get(id).map(|install| &install.0) {
            return Err(PlatformError::new(
                error_code::APP_CHANGED,
                "主库快照之后应用安装轮次已改变",
            ));
        }
        let path = output.join(format!("{id}.sqlite3"));
        let data = snapshot_database(db, db_path, id, &path).await?;
        let after: Option<String> =
            sqlx::query_scalar("SELECT generation FROM app_installations WHERE id=?")
                .bind(id)
                .fetch_optional(&db.pool)
                .await?;
        if before != after {
            return Err(PlatformError::new(
                error_code::APP_CHANGED,
                "应用安装轮次在快照期间改变",
            ));
        }
        apps.insert(id.clone(), data);
    }
    let kv_path = output.join("app-kv.json");
    let mut snapshot_connection = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(main)
            .read_only(true)
            .pragma("trusted_schema", "OFF"),
    )
    .await?;
    let kv_records: Vec<KvRecord> = sqlx::query_as(
        "SELECT app_id,key,value,revision,updated_at,bytes FROM app_kv ORDER BY app_id,key",
    )
    .fetch_all(&mut snapshot_connection)
    .await?;
    snapshot_connection.close().await?;
    if kv_records.len() > MAX_APPS * 4096 {
        return Err(failure());
    }
    let mut kv_by_app: BTreeMap<String, Vec<KvRecord>> = BTreeMap::new();
    for row in &kv_records {
        if !valid_app_id(&row.app_id) || row.key.is_empty() || row.bytes < 0 {
            return Err(failure());
        }
        kv_by_app
            .entry(row.app_id.clone())
            .or_default()
            .push(row.clone());
    }
    let kv_apps = kv_by_app
        .iter()
        .map(|(id, rows)| {
            Ok((
                id.clone(),
                crate::engine::upload::to_hex(&Sha256::digest(serde_json::to_vec(rows)?)),
            ))
        })
        .collect::<PlatformResult<BTreeMap<_, _>>>()?;
    let app_contexts = namespace_ids
        .into_iter()
        .map(|id| {
            let context = match installs.get(&id) {
                Some((_, manifest, target, package_sha256)) => {
                    serde_json::to_vec(&(manifest, target, package_sha256))?
                }
                None => b"app-state-without-install-record".to_vec(),
            };
            Ok((id, crate::engine::upload::to_hex(&Sha256::digest(context))))
        })
        .collect::<PlatformResult<BTreeMap<_, _>>>()?;
    tokio::fs::write(&kv_path, serde_json::to_vec(&kv_records)?).await?;
    let manifest = Manifest {
        format: 2,
        category: ArchiveCategory::Full,
        host: Some(blob(main).await?),
        apps,
        kv: Some(blob(&kv_path).await?),
        kv_apps,
        app_contexts,
    };
    tokio::fs::write(output.join("manifest.json"), serde_json::to_vec(&manifest)?).await?;
    Ok(())
}
pub(crate) async fn create(
    db: &Db,
    db_path: &str,
    main: &Path,
    destination: &Path,
) -> PlatformResult<DatabaseDigests> {
    let staging = tempfile::tempdir()?;
    snapshot_apps(db, db_path, main, staging.path()).await?;
    let manifest: Manifest =
        serde_json::from_slice(&std::fs::read(staging.path().join("manifest.json"))?)?;
    let digest = apps_digest(&manifest.apps, &manifest.kv_apps)?;
    let mut total = manifest.host.as_ref().ok_or_else(failure)?.size.0;
    for value in manifest.apps.values().flatten() {
        total = total.checked_add(value.size.0).ok_or_else(failure)?;
    }
    if total > MAX_BYTES {
        return Err(failure());
    }
    let mut manifest = manifest;
    manifest.kv = None;
    manifest.kv_apps.clear();
    tokio::fs::write(
        staging.path().join("manifest.json"),
        serde_json::to_vec(&manifest)?,
    )
    .await?;
    let source = main.to_owned();
    let destination = destination.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut archive = tar::Builder::new(std::fs::File::create(destination)?);
        append(
            &mut archive,
            "manifest.json",
            &staging.path().join("manifest.json"),
        )?;
        append(&mut archive, "host.sqlite3", &source)?;
        for (id, value) in &manifest.apps {
            if value.is_some() {
                append(
                    &mut archive,
                    &format!("apps/{id}/app.sqlite3"),
                    &staging.path().join(format!("{id}.sqlite3")),
                )?;
            }
        }
        let file = archive.into_inner()?;
        file.sync_all()?;
        Ok::<_, PlatformError>(())
    })
    .await
    .map_err(|_| failure())??;
    Ok(digest)
}

pub(crate) async fn create_main(main: &Path, destination: &Path) -> PlatformResult<()> {
    let manifest = Manifest {
        format: 2,
        category: ArchiveCategory::Main,
        host: Some(blob(main).await?),
        apps: BTreeMap::new(),
        kv: None,
        kv_apps: BTreeMap::new(),
        app_contexts: current_app_contexts(main).await?,
    };
    let staging = tempfile::tempdir()?;
    let manifest_path = staging.path().join("manifest.json");
    tokio::fs::write(&manifest_path, serde_json::to_vec(&manifest)?).await?;
    let source = main.to_owned();
    let destination = destination.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut archive = tar::Builder::new(std::fs::File::create(destination)?);
        append(&mut archive, "manifest.json", &manifest_path)?;
        append(&mut archive, "host.sqlite3", &source)?;
        archive.into_inner()?.sync_all()?;
        Ok::<_, PlatformError>(())
    })
    .await
    .map_err(|_| failure())??;
    Ok(())
}

pub(crate) async fn scrub_main_snapshot(main: &Path) -> PlatformResult<()> {
    use sqlx::Connection;
    let mut connection = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(main)
            .pragma("trusted_schema", "OFF"),
    )
    .await?;
    sqlx::query("DELETE FROM app_kv")
        .execute(&mut connection)
        .await?;
    sqlx::query("VACUUM").execute(&mut connection).await?;
    connection.close().await?;
    Ok(())
}

pub(crate) async fn create_apps(
    db: &Db,
    db_path: &str,
    main: &Path,
    destination: &Path,
) -> PlatformResult<DatabaseDigests> {
    let staging = tempfile::tempdir()?;
    snapshot_apps(db, db_path, main, staging.path()).await?;
    let mut manifest: Manifest =
        serde_json::from_slice(&std::fs::read(staging.path().join("manifest.json"))?)?;
    let digest = apps_digest(&manifest.apps, &manifest.kv_apps)?;
    manifest.category = ArchiveCategory::Apps;
    let mut total = manifest.kv.as_ref().ok_or_else(failure)?.size.0;
    for value in manifest.apps.values().flatten() {
        total = total.checked_add(value.size.0).ok_or_else(failure)?;
    }
    if total > MAX_BYTES {
        return Err(failure());
    }
    manifest.host = None;
    tokio::fs::write(
        staging.path().join("manifest.json"),
        serde_json::to_vec(&manifest)?,
    )
    .await?;
    let destination = destination.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut archive = tar::Builder::new(std::fs::File::create(destination)?);
        append(
            &mut archive,
            "manifest.json",
            &staging.path().join("manifest.json"),
        )?;
        append(
            &mut archive,
            "app-kv.json",
            &staging.path().join("app-kv.json"),
        )?;
        for (id, value) in &manifest.apps {
            if value.is_some() {
                append(
                    &mut archive,
                    &format!("apps/{id}/app.sqlite3"),
                    &staging.path().join(format!("{id}.sqlite3")),
                )?;
            }
        }
        let file = archive.into_inner()?;
        file.sync_all()?;
        Ok::<_, PlatformError>(())
    })
    .await
    .map_err(|_| failure())??;
    Ok(digest)
}
fn append(
    archive: &mut tar::Builder<std::fs::File>,
    name: &str,
    source: &Path,
) -> PlatformResult<()> {
    let mut file = std::fs::File::open(source)?;
    let mut header = tar::Header::new_gnu();
    header.set_size(file.metadata()?.len());
    header.set_mode(0o600);
    header.set_entry_type(tar::EntryType::Regular);
    header.set_cksum();
    archive.append_data(&mut header, name, &mut file)?;
    Ok(())
}
/// 旧 SQLite、主库文件、合并归档和插件归档都只接受固定普通文件。
pub(crate) async fn extract(
    source: &Path,
    main: &Path,
    apps: &Path,
) -> PlatformResult<ArchiveKind> {
    let mut header = [0u8; 16];
    std::fs::File::open(source)?.read_exact(&mut header)?;
    if &header == b"SQLite format 3\0" {
        std::fs::copy(source, main)?;
        return Ok(ArchiveKind::LegacyMain);
    }
    std::fs::create_dir_all(apps)?;
    let source = source.to_owned();
    let main = main.to_owned();
    let directory = apps.to_owned();
    let verify_main = main.clone();
    tokio::task::spawn_blocking(move || {
        let mut archive = tar::Archive::new(std::fs::File::open(source)?);
        let mut names = BTreeSet::new();
        let mut total = 0u64;
        for entry in archive.entries()?.raw(true) {
            let mut entry = entry?;
            if !entry.header().entry_type().is_file() {
                return Err(failure());
            }
            let path = entry.path()?.to_str().ok_or_else(failure)?.to_owned();
            if !names.insert(path.clone()) || names.len() > MAX_APPS + 3 {
                return Err(failure());
            }
            let size = entry.header().size()?;
            total = total.checked_add(size).ok_or_else(failure)?;
            if total > MAX_BYTES {
                return Err(failure());
            }
            let output = match path.as_str() {
                "host.sqlite3" => main.clone(),
                "manifest.json" => {
                    if size > 1024 * 1024 {
                        return Err(failure());
                    }
                    directory.join("manifest.json")
                }
                "app-kv.json" => directory.join("app-kv.json"),
                _ => {
                    let id = path
                        .strip_prefix("apps/")
                        .and_then(|path| path.strip_suffix("/app.sqlite3"))
                        .filter(|id| valid_app_id(id))
                        .ok_or_else(failure)?;
                    directory.join(format!("{id}.sqlite3"))
                }
            };
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(output)?;
            let copied = std::io::copy(&mut entry, &mut file)?;
            if copied != size {
                return Err(failure());
            }
            file.flush()?;
            file.sync_all()?;
        }
        if !names.contains("manifest.json") {
            return Err(failure());
        }
        let bytes = std::fs::read(directory.join("manifest.json"))?;
        let value =
            tgdrive_contract::validation::parse_unique_json(&bytes).map_err(|_| failure())?;
        let manifest: Manifest = serde_json::from_value(value)?;
        if !(1..=2).contains(&manifest.format) || manifest.apps.len() > MAX_APPS {
            return Err(failure());
        }
        let has_host = manifest.host.is_some();
        if names.contains("host.sqlite3") != has_host {
            return Err(failure());
        }
        if names.contains("app-kv.json") != manifest.kv.is_some() {
            return Err(failure());
        }
        for (id, data) in &manifest.apps {
            if !valid_app_id(id)
                || data
                    .as_ref()
                    .is_some_and(|data| !valid_sha256(&data.sha256) || data.size.0 == 0)
            {
                return Err(failure());
            }
            if data.is_some() && !names.contains(&format!("apps/{id}/app.sqlite3")) {
                return Err(failure());
            }
            if data.is_none() && names.contains(&format!("apps/{id}/app.sqlite3")) {
                return Err(failure());
            }
        }
        let expected_names = 1
            + usize::from(has_host)
            + usize::from(manifest.kv.is_some())
            + manifest.apps.values().filter(|data| data.is_some()).count();
        if names.len() != expected_names {
            return Err(failure());
        }
        if !has_host && (manifest.format < 2 || manifest.kv.is_none()) {
            return Err(failure());
        }
        if manifest.category == ArchiveCategory::Main
            && (!has_host || !manifest.apps.is_empty() || manifest.kv.is_some())
        {
            return Err(failure());
        }
        if !has_host && manifest.category != ArchiveCategory::Apps {
            return Err(failure());
        }
        Ok::<_, PlatformError>(())
    })
    .await
    .map_err(|_| failure())??;
    let manifest = read_manifest(apps)?;
    verify_apps(apps, &manifest).await?;
    if manifest.host.is_some() {
        verify(verify_main.as_path(), &manifest).await?;
        match manifest.category {
            ArchiveCategory::Main => Ok(ArchiveKind::Main),
            ArchiveCategory::Full => Ok(ArchiveKind::Full),
            ArchiveCategory::Apps => Err(failure()),
        }
    } else {
        Ok(ArchiveKind::Apps)
    }
}
fn read_manifest(apps: &Path) -> PlatformResult<Manifest> {
    let value = tgdrive_contract::validation::parse_unique_json(&std::fs::read(
        apps.join("manifest.json"),
    )?)
    .map_err(|_| failure())?;
    Ok(serde_json::from_value(value)?)
}
async fn verify_apps(apps: &Path, manifest: &Manifest) -> PlatformResult<()> {
    for (id, expected) in &manifest.apps {
        if !valid_app_id(id)
            || expected
                .as_ref()
                .is_some_and(|item| !valid_sha256(&item.sha256) || item.size.0 == 0)
        {
            return Err(failure());
        }
        if let Some(expected) = expected {
            let path = apps.join(format!("{id}.sqlite3"));
            let actual = blob(&path).await?;
            if actual.sha256 != expected.sha256 || actual.size != expected.size {
                return Err(failure());
            }
            validate_application_database(&path).await?;
        }
    }
    match &manifest.kv {
        Some(expected) => {
            let path = apps.join("app-kv.json");
            let actual = blob(&path).await?;
            if actual.sha256 != expected.sha256 || actual.size != expected.size {
                return Err(failure());
            }
            let rows: Vec<KvRecord> = serde_json::from_slice(&std::fs::read(path)?)?;
            let actual_digests = kv_digests(&rows)?;
            if actual_digests != manifest.kv_apps {
                return Err(failure());
            }
        }
        None if !manifest.kv_apps.is_empty() => return Err(failure()),
        None => {}
    }
    Ok(())
}
fn kv_digests(rows: &[KvRecord]) -> PlatformResult<BTreeMap<String, String>> {
    let mut by_app: BTreeMap<String, Vec<KvRecord>> = BTreeMap::new();
    for row in rows {
        if !valid_app_id(&row.app_id) || row.key.is_empty() || row.bytes < 0 {
            return Err(failure());
        }
        by_app
            .entry(row.app_id.clone())
            .or_default()
            .push(row.clone());
    }
    by_app
        .iter()
        .map(|(id, app_rows)| {
            Ok((
                id.clone(),
                crate::engine::upload::to_hex(&Sha256::digest(serde_json::to_vec(app_rows)?)),
            ))
        })
        .collect()
}
async fn verify(main: &Path, manifest: &Manifest) -> PlatformResult<()> {
    let host_expected = manifest.host.as_ref().ok_or_else(failure)?;
    let host = blob(main).await?;
    if host_expected.sha256 != host.sha256 || host_expected.size != host.size {
        return Err(failure());
    }
    let known = namespaces(main).await?;
    match manifest.category {
        ArchiveCategory::Full => {
            if manifest.apps.keys().cloned().collect::<BTreeSet<_>>() != known {
                return Err(failure());
            }
        }
        ArchiveCategory::Main => {
            if !manifest.apps.is_empty() || manifest.kv.is_some() || !manifest.kv_apps.is_empty() {
                return Err(failure());
            }
        }
        ArchiveCategory::Apps => return Err(failure()),
    }
    if (manifest.category != ArchiveCategory::Full || !manifest.app_contexts.is_empty())
        && manifest.app_contexts != current_app_contexts(main).await?
    {
        return Err(failure());
    }
    Ok(())
}

pub(crate) async fn validate_apps_against_host(main: &Path, apps: &Path) -> PlatformResult<()> {
    let manifest = read_manifest(apps)?;
    if manifest.host.is_some() || manifest.category != ArchiveCategory::Apps {
        return Err(failure());
    }
    let known = namespaces(main).await?;
    if manifest.apps.keys().cloned().collect::<BTreeSet<_>>() != known {
        return Err(PlatformError::new(
            error_code::APP_CHANGED,
            "插件备份与当前安装的应用命名空间不匹配",
        ));
    }
    if manifest.app_contexts != current_app_contexts(main).await? {
        return Err(PlatformError::new(
            error_code::APP_CHANGED,
            "插件备份与当前应用安装清单不匹配",
        ));
    }
    Ok(())
}

pub(crate) async fn prepare_main_restore(
    apps: &Path,
    candidate_main: &Path,
    live_db: &Db,
) -> PlatformResult<()> {
    let manifest = read_manifest(apps)?;
    if manifest.category != ArchiveCategory::Main || manifest.host.is_none() {
        return Err(failure());
    }
    let staging = tempfile::tempdir()?;
    let current_main = staging.path().join("current.sqlite3");
    let mut connection = live_db.pool.acquire().await?;
    sqlx::query("VACUUM INTO ?")
        .bind(current_main.to_string_lossy().as_ref())
        .execute(&mut *connection)
        .await?;
    drop(connection);
    if manifest.app_contexts != current_app_contexts(&current_main).await? {
        return Err(PlatformError::new(
            error_code::APP_CHANGED,
            "主库备份的应用安装信息与当前插件数据不匹配，请选择同一轮的插件数据备份",
        ));
    }

    let records: Vec<KvRecord> = sqlx::query_as(
        "SELECT app_id,key,value,revision,updated_at,bytes FROM app_kv ORDER BY app_id,key",
    )
    .fetch_all(&live_db.pool)
    .await?;
    let candidate_path = candidate_main.to_str().ok_or_else(failure)?;
    let candidate_db = Db::open(candidate_path).await.map_err(|_| failure())?;
    let result = async {
        let mut tx = candidate_db.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query("DELETE FROM app_kv").execute(&mut *tx).await?;
        for row in records {
            sqlx::query("INSERT INTO app_kv(app_id,key,value,revision,updated_at,bytes) VALUES(?,?,?,?,?,?)")
                .bind(row.app_id)
                .bind(row.key)
                .bind(row.value)
                .bind(row.revision)
                .bind(row.updated_at)
                .bind(row.bytes)
                .execute(&mut *tx)
                .await?;
        }
        let (_, apps_revision) = live_db
            .backup_category_revisions()
            .await
            .map_err(|_| failure())?;
        sqlx::query("UPDATE backup_category_revisions SET apps_revision=? WHERE id=1")
            .bind(apps_revision)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok::<(), PlatformError>(())
    }.await;
    candidate_db.close().await;
    result?;
    Ok(())
}
pub(super) async fn validate_application_database(path: &Path) -> PlatformResult<()> {
    use sqlx::Connection;
    let mut header = [0u8; 16];
    std::fs::File::open(path)?.read_exact(&mut header)?;
    if &header != b"SQLite format 3\0" {
        return Err(failure());
    }
    let mut connection = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            .pragma("trusted_schema", "OFF")
            .pragma("query_only", "ON"),
    )
    .await?;
    let checks: Vec<(String,)> = sqlx::query_as("PRAGMA quick_check(1)")
        .fetch_all(&mut connection)
        .await?;
    connection.close().await?;
    if checks.len() != 1 || checks[0].0 != "ok" {
        return Err(failure());
    }
    Ok(())
}
pub(crate) async fn bundle_digest(main: &Path, apps: &Path) -> PlatformResult<String> {
    let mut sha = Sha256::new();
    sha.update(blob(main).await?.sha256);
    let bytes = std::fs::read(apps.join("manifest.json"))?;
    sha.update(&bytes);
    let manifest: Manifest = serde_json::from_value(
        tgdrive_contract::validation::parse_unique_json(&bytes).map_err(|_| failure())?,
    )?;
    verify_apps(apps, &manifest).await?;
    match manifest.category {
        ArchiveCategory::Full => {
            if manifest.apps.keys().cloned().collect::<BTreeSet<_>>() != namespaces(main).await? {
                return Err(failure());
            }
            if !manifest.app_contexts.is_empty()
                && manifest.app_contexts != current_app_contexts(main).await?
            {
                return Err(failure());
            }
        }
        ArchiveCategory::Main => {
            if !manifest.apps.is_empty()
                || manifest.app_contexts != current_app_contexts(main).await?
            {
                return Err(failure());
            }
        }
        ArchiveCategory::Apps => validate_apps_against_host(main, apps).await?,
    }
    for (id, expected) in manifest.apps {
        if let Some(expected) = expected {
            let actual = blob(&apps.join(format!("{id}.sqlite3"))).await?;
            if actual.size != expected.size || actual.sha256 != expected.sha256 {
                return Err(failure());
            }
            sha.update(id);
            sha.update(actual.sha256);
        }
    }
    Ok(crate::engine::upload::to_hex(&sha.finalize()))
}
pub(crate) async fn restore_apps(
    db: &Db,
    db_path: &str,
    apps: Option<&Path>,
) -> PlatformResult<()> {
    let manifest = if let Some(apps) = apps {
        Some(read_manifest(apps)?)
    } else {
        None
    };
    let mut entries = if let Some(manifest) = &manifest {
        manifest.apps.clone()
    } else {
        namespaces(Path::new(db_path))
            .await?
            .into_iter()
            .map(|id| (id, None))
            .collect()
    };
    let root = data_root(db_path);
    let preserve_sidecars = manifest
        .as_ref()
        .is_some_and(|value| value.category != ArchiveCategory::Full);
    if !preserve_sidecars && root.exists() {
        for id in super::safe_fs::Directory::open(&root, false)?.names()? {
            if valid_app_id(&id) {
                entries.entry(id).or_insert(None);
            }
        }
    }
    for (id, data) in entries {
        if !valid_app_id(&id) {
            return Err(failure());
        }
        let app = root.join(&id);
        let old_owner = std::fs::symlink_metadata(&app)
            .ok()
            .map(|metadata| metadata.gid());
        super::safe_fs::remove_tree_owner(&app, "state", old_owner)?;
        let identity = system::identity(db, &id).await?;
        system::prepare_layout(&root, &id, identity)?;
        if let Some(expected) = data {
            let source = apps.ok_or_else(failure)?.join(format!("{id}.sqlite3"));
            let actual = blob(&source).await?;
            if actual.size != expected.size || actual.sha256 != expected.sha256 {
                return Err(failure());
            }
            validate_application_database(&source).await?;
            let directory = super::safe_fs::Directory::open(&app, false)?.child_owner(
                "state",
                false,
                Some(identity.uid),
            )?;
            let mut input = std::fs::File::open(source)?;
            directory.write_atomic_reader("app.sqlite3", &mut input)?;
            directory.file_permissions("app.sqlite3", identity.uid, identity.gid, 0o600)?;
        }
    }
    if let (Some(apps), Some(manifest), Some(expected)) = (
        apps,
        manifest.as_ref(),
        manifest.as_ref().and_then(|item| item.kv.as_ref()),
    ) {
        let actual = blob(&apps.join("app-kv.json")).await?;
        if actual.size != expected.size || actual.sha256 != expected.sha256 {
            return Err(failure());
        }
        let rows: Vec<KvRecord> =
            serde_json::from_slice(&std::fs::read(apps.join("app-kv.json"))?)?;
        if kv_digests(&rows)? != manifest.kv_apps {
            return Err(failure());
        }
        let mut tx = db.pool.begin_with("BEGIN IMMEDIATE").await?;
        for id in manifest.app_contexts.keys().chain(manifest.kv_apps.keys()) {
            sqlx::query("DELETE FROM app_kv WHERE app_id=?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        for row in rows {
            sqlx::query("INSERT INTO app_kv(app_id,key,value,revision,updated_at,bytes) VALUES(?,?,?,?,?,?)")
                .bind(row.app_id)
                .bind(row.key)
                .bind(row.value)
                .bind(row.revision)
                .bind(row.updated_at)
                .bind(row.bytes)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
    }
    Ok(())
}
