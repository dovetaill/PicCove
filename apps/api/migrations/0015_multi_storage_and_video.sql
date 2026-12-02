-- 1. 扩展 storage_locations 支持异构多协议与健康快照
ALTER TABLE storage_locations
    ALTER COLUMN path DROP NOT NULL,
    ADD COLUMN name TEXT,
    ADD COLUMN kind TEXT NOT NULL DEFAULT 'local'
        CHECK (kind IN ('local', 'sftp', 'openlist', 'webdav', 'ftp', 's3', 'gdrive', 'onedrive')),
    ADD COLUMN provider TEXT NOT NULL DEFAULT 'local_fs',
    ADD COLUMN config JSONB NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN credentials_cipher BYTEA,
    ADD COLUMN delivery_mode TEXT NOT NULL DEFAULT 'proxy'
        CHECK (delivery_mode IN ('proxy', 'public_cdn_redirect', 'presigned_redirect')),
    ADD COLUMN public_base_url TEXT,
    ADD COLUMN max_bytes BIGINT CHECK (max_bytes IS NULL OR max_bytes > 0),
    ADD COLUMN allow_user_select BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN enabled BOOLEAN NOT NULL DEFAULT TRUE,
    ADD COLUMN health_status TEXT NOT NULL DEFAULT 'ok'
        CHECK (health_status IN ('ok', 'error', 'auth_expired', 'untested')),
    ADD COLUMN cached_available_bytes BIGINT,
    ADD COLUMN cached_total_bytes BIGINT,
    ADD COLUMN last_latency_ms INTEGER,
    ADD COLUMN last_error TEXT,
    ADD COLUMN checked_at TIMESTAMPTZ,
    ADD CONSTRAINT storage_locations_local_path_chk
        CHECK ((kind = 'local' AND path IS NOT NULL) OR (kind <> 'local' AND path IS NULL));

ALTER TABLE storage_locations DROP CONSTRAINT storage_locations_path_key;
CREATE UNIQUE INDEX storage_locations_local_path_idx
    ON storage_locations (path) WHERE kind = 'local';

UPDATE storage_locations
SET name = CASE
    WHEN path = '/data/uploads' THEN '本机默认存储 (/data/uploads)'
    ELSE '本机挂载目录 (' || path || ')'
END
WHERE name IS NULL;
ALTER TABLE storage_locations ALTER COLUMN name SET NOT NULL;

-- 2. settings 增加默认存储路由 + 图片/视频独立可调上限
ALTER TABLE settings
    ADD COLUMN default_storage_id UUID REFERENCES storage_locations(id),
    ADD COLUMN video_upload_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    ADD COLUMN max_image_bytes BIGINT NOT NULL DEFAULT 26214400
        CHECK (max_image_bytes BETWEEN 1048576 AND 209715200),       -- 1 MiB ~ 200 MiB，默认 25 MiB
    ADD COLUMN max_video_bytes BIGINT NOT NULL DEFAULT 524288000
        CHECK (max_video_bytes BETWEEN 10485760 AND 21474836480);    -- 10 MiB ~ 20 GiB，默认 500 MiB

ALTER TABLE albums
    ADD COLUMN default_storage_id UUID REFERENCES storage_locations(id) ON DELETE SET NULL;

ALTER TABLE api_tokens
    ADD COLUMN default_storage_id UUID REFERENCES storage_locations(id) ON DELETE SET NULL;

-- 3. images 解耦逻辑外链键与物理存储引用、增加媒体类型与上传状态机
ALTER TABLE images
    ADD COLUMN storage_id UUID REFERENCES storage_locations(id),
    ADD COLUMN object_key TEXT,
    ADD COLUMN remote_id TEXT,
    ADD COLUMN media_kind TEXT NOT NULL DEFAULT 'image'
        CHECK (media_kind IN ('image', 'video')),
    ADD COLUMN duration_ms BIGINT CHECK (duration_ms IS NULL OR duration_ms >= 0),
    ADD COLUMN upload_state TEXT NOT NULL DEFAULT 'ready'
        CHECK (upload_state IN ('uploading', 'ready', 'deleting'));

UPDATE images SET object_key = storage_key WHERE object_key IS NULL;
ALTER TABLE images ALTER COLUMN object_key SET NOT NULL;

UPDATE images i
SET storage_id = s.id
FROM storage_locations s
WHERE i.storage_id IS NULL AND s.kind = 'local' AND s.path = i.storage_root;

UPDATE images
SET upload_state = 'deleting'
WHERE deleted_at IS NOT NULL AND upload_state = 'ready';

CREATE INDEX images_storage_usage_idx
    ON images (storage_id) WHERE deleted_at IS NULL;
CREATE INDEX images_cleanup_state_idx
    ON images (upload_state, deleted_at, id) WHERE deleted_at IS NOT NULL;

-- 4. file_job_items 支持跨异构存储的双端精确对象引用
ALTER TABLE file_job_items
    ADD COLUMN source_remote_id TEXT,
    ADD COLUMN target_key TEXT,
    ADD COLUMN target_remote_id TEXT;

UPDATE file_job_items SET target_key = source_key WHERE target_key IS NULL;
