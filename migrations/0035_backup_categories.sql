-- 为每日备份按主库与应用数据分别追踪变化。
CREATE TABLE backup_category_revisions (
    id INTEGER PRIMARY KEY CHECK(id=1),
    main_revision INTEGER NOT NULL,
    apps_revision INTEGER NOT NULL
);
INSERT INTO backup_category_revisions(id,main_revision,apps_revision)
SELECT 1,revision,0 FROM data_revision WHERE id=1;

CREATE TRIGGER backup_category_nodes_insert AFTER INSERT ON nodes BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_nodes_delete AFTER DELETE ON nodes BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_nodes_update AFTER UPDATE ON nodes BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_chunks_insert AFTER INSERT ON chunks BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_chunks_delete AFTER DELETE ON chunks BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_chunks_update AFTER UPDATE ON chunks BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_shares_insert AFTER INSERT ON shares BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_shares_delete AFTER DELETE ON shares BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_shares_update AFTER UPDATE ON shares
WHEN NEW.downloads=OLD.downloads BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_trash_insert AFTER INSERT ON trash BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_trash_delete AFTER DELETE ON trash BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_trash_update AFTER UPDATE ON trash BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_targets_insert AFTER INSERT ON storage_targets BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_targets_delete AFTER DELETE ON storage_targets BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_targets_update AFTER UPDATE ON storage_targets BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_inbox_sources_insert AFTER INSERT ON inbox_sources BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_inbox_sources_delete AFTER DELETE ON inbox_sources BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_inbox_sources_update AFTER UPDATE ON inbox_sources BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_settings_insert AFTER INSERT ON settings
WHEN NEW.k NOT IN (
    'extra.backup_telegram_last_ts','extra.backup_webdav_last_ts',
    'extra.backup_s3_last_ts','extra.backup_last_ts',
    'extra.backup_msg_groups','extra.backup_msg_ids',
    'extra.backup_webdav_history','extra.backup_s3_history',
    'extra.backup_telegram_data_revision','extra.backup_webdav_data_revision',
    'extra.backup_s3_data_revision','extra.inbox_offset','extra.seen_chats'
) AND NEW.k NOT GLOB 'extra.backup_*_revision'
  AND NEW.k NOT GLOB 'extra.backup_*_last_ts'
  AND NEW.k NOT GLOB 'extra.backup_*_history'
  AND NEW.k NOT GLOB 'extra.inbox_offset.*'
  AND NEW.k NOT GLOB 'extra.inbox_failure.*'
  AND NEW.k NOT GLOB 'mtproto.session.*' BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_settings_update AFTER UPDATE ON settings
WHEN OLD.k=NEW.k AND OLD.v IS NOT NEW.v AND NEW.k NOT IN (
    'extra.backup_telegram_last_ts','extra.backup_webdav_last_ts',
    'extra.backup_s3_last_ts','extra.backup_last_ts',
    'extra.backup_msg_groups','extra.backup_msg_ids',
    'extra.backup_webdav_history','extra.backup_s3_history',
    'extra.backup_telegram_data_revision','extra.backup_webdav_data_revision',
    'extra.backup_s3_data_revision','extra.inbox_offset','extra.seen_chats'
) AND NEW.k NOT GLOB 'extra.backup_*_revision'
  AND NEW.k NOT GLOB 'extra.backup_*_last_ts'
  AND NEW.k NOT GLOB 'extra.backup_*_history'
  AND NEW.k NOT GLOB 'extra.inbox_offset.*'
  AND NEW.k NOT GLOB 'extra.inbox_failure.*'
  AND NEW.k NOT GLOB 'mtproto.session.*' BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_settings_delete AFTER DELETE ON settings
WHEN OLD.k NOT IN (
    'extra.backup_telegram_last_ts','extra.backup_webdav_last_ts',
    'extra.backup_s3_last_ts','extra.backup_last_ts',
    'extra.backup_msg_groups','extra.backup_msg_ids',
    'extra.backup_webdav_history','extra.backup_s3_history',
    'extra.backup_telegram_data_revision','extra.backup_webdav_data_revision',
    'extra.backup_s3_data_revision','extra.inbox_offset','extra.seen_chats'
) AND OLD.k NOT GLOB 'extra.backup_*_revision'
  AND OLD.k NOT GLOB 'extra.backup_*_last_ts'
  AND OLD.k NOT GLOB 'extra.backup_*_history'
  AND OLD.k NOT GLOB 'extra.inbox_offset.*'
  AND OLD.k NOT GLOB 'extra.inbox_failure.*'
  AND OLD.k NOT GLOB 'mtproto.session.*' BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;

CREATE TRIGGER backup_category_installations_insert AFTER INSERT ON app_installations BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1,apps_revision=apps_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_installations_delete AFTER DELETE ON app_installations BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1,apps_revision=apps_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_installations_update AFTER UPDATE ON app_installations BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_installation_context_update AFTER UPDATE ON app_installations
WHEN OLD.manifest IS NOT NEW.manifest OR OLD.target IS NOT NEW.target
  OR OLD.package_sha256 IS NOT NEW.package_sha256 BEGIN
    UPDATE backup_category_revisions SET apps_revision=apps_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_app_kv_insert AFTER INSERT ON app_kv BEGIN
    UPDATE backup_category_revisions SET apps_revision=apps_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_app_kv_delete AFTER DELETE ON app_kv BEGIN
    UPDATE backup_category_revisions SET apps_revision=apps_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_app_kv_update AFTER UPDATE ON app_kv BEGIN
    UPDATE backup_category_revisions SET apps_revision=apps_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_identities_insert AFTER INSERT ON app_runtime_identities BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1,apps_revision=apps_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_identities_delete AFTER DELETE ON app_runtime_identities BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1,apps_revision=apps_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_identities_update AFTER UPDATE ON app_runtime_identities BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1,apps_revision=apps_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_bindings_insert AFTER INSERT ON app_package_bindings BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_bindings_delete AFTER DELETE ON app_package_bindings BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_bindings_update AFTER UPDATE ON app_package_bindings BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_release_insert AFTER INSERT ON app_release_history BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_release_update AFTER UPDATE ON app_release_history
WHEN OLD.manifest IS NOT NEW.manifest OR OLD.packages IS NOT NEW.packages BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_release_delete AFTER DELETE ON app_release_history BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_catalog_insert AFTER INSERT ON app_catalog_snapshots BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_catalog_update AFTER UPDATE ON app_catalog_snapshots
WHEN OLD.raw_catalog IS NOT NEW.raw_catalog BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_catalog_delete AFTER DELETE ON app_catalog_snapshots BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_root_insert AFTER INSERT ON app_root_selection BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_root_update AFTER UPDATE ON app_root_selection
WHEN OLD.app_id IS NOT NEW.app_id BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;
CREATE TRIGGER backup_category_root_delete AFTER DELETE ON app_root_selection BEGIN
    UPDATE backup_category_revisions SET main_revision=main_revision+1 WHERE id=1;
END;

-- 新增的类别时间、基准与远端历史同样是备份运行状态，不应污染旧总修订号。
DROP TRIGGER data_revision_settings_insert;
DROP TRIGGER data_revision_settings_update;
DROP TRIGGER data_revision_settings_delete;
CREATE TRIGGER data_revision_settings_insert AFTER INSERT ON settings
WHEN NEW.k NOT IN (
    'extra.backup_telegram_last_ts','extra.backup_webdav_last_ts',
    'extra.backup_s3_last_ts','extra.backup_last_ts',
    'extra.backup_msg_groups','extra.backup_msg_ids',
    'extra.backup_webdav_history','extra.backup_s3_history',
    'extra.backup_telegram_data_revision','extra.backup_webdav_data_revision',
    'extra.backup_s3_data_revision','extra.inbox_offset','extra.seen_chats'
) AND NEW.k NOT GLOB 'extra.backup_*_revision'
  AND NEW.k NOT GLOB 'extra.backup_*_last_ts'
  AND NEW.k NOT GLOB 'extra.backup_*_history'
  AND NEW.k NOT GLOB 'extra.inbox_offset.*'
  AND NEW.k NOT GLOB 'extra.inbox_failure.*'
  AND NEW.k NOT GLOB 'mtproto.session.*' BEGIN
    UPDATE data_revision SET revision=revision+1 WHERE id=1;
END;
CREATE TRIGGER data_revision_settings_update AFTER UPDATE ON settings
WHEN OLD.k=NEW.k AND OLD.v IS NOT NEW.v AND NEW.k NOT IN (
    'extra.backup_telegram_last_ts','extra.backup_webdav_last_ts',
    'extra.backup_s3_last_ts','extra.backup_last_ts',
    'extra.backup_msg_groups','extra.backup_msg_ids',
    'extra.backup_webdav_history','extra.backup_s3_history',
    'extra.backup_telegram_data_revision','extra.backup_webdav_data_revision',
    'extra.backup_s3_data_revision','extra.inbox_offset','extra.seen_chats'
) AND NEW.k NOT GLOB 'extra.backup_*_revision'
  AND NEW.k NOT GLOB 'extra.backup_*_last_ts'
  AND NEW.k NOT GLOB 'extra.backup_*_history'
  AND NEW.k NOT GLOB 'extra.inbox_offset.*'
  AND NEW.k NOT GLOB 'extra.inbox_failure.*'
  AND NEW.k NOT GLOB 'mtproto.session.*' BEGIN
    UPDATE data_revision SET revision=revision+1 WHERE id=1;
END;
CREATE TRIGGER data_revision_settings_delete AFTER DELETE ON settings
WHEN OLD.k NOT IN (
    'extra.backup_telegram_last_ts','extra.backup_webdav_last_ts',
    'extra.backup_s3_last_ts','extra.backup_last_ts',
    'extra.backup_msg_groups','extra.backup_msg_ids',
    'extra.backup_webdav_history','extra.backup_s3_history',
    'extra.backup_telegram_data_revision','extra.backup_webdav_data_revision',
    'extra.backup_s3_data_revision','extra.inbox_offset','extra.seen_chats'
) AND OLD.k NOT GLOB 'extra.backup_*_revision'
  AND OLD.k NOT GLOB 'extra.backup_*_last_ts'
  AND OLD.k NOT GLOB 'extra.backup_*_history'
  AND OLD.k NOT GLOB 'extra.inbox_offset.*'
  AND OLD.k NOT GLOB 'extra.inbox_failure.*'
  AND OLD.k NOT GLOB 'mtproto.session.*' BEGIN
    UPDATE data_revision SET revision=revision+1 WHERE id=1;
END;
