ALTER TABLE file_job_items
    ADD COLUMN source_cleaned BOOLEAN NOT NULL DEFAULT FALSE;

UPDATE file_job_items m
SET source_cleaned = TRUE
FROM file_jobs mj, file_jobs cj, file_job_items c
WHERE m.job_id = mj.id
  AND mj.kind = 'migration'
  AND cj.kind = 'cleanup'
  AND cj.status = 'completed'
  AND cj.created_at >= mj.created_at
  AND cj.source_id = mj.source_id
  AND cj.target_id = mj.target_id
  AND c.job_id = cj.id
  AND c.status = 'completed'
  AND c.image_id = m.image_id
  AND c.source_key = m.source_key
  AND c.sha256 IS NOT DISTINCT FROM m.sha256;

ALTER TABLE file_jobs
    DROP CONSTRAINT file_jobs_source_id_fkey,
    DROP CONSTRAINT file_jobs_target_id_fkey,
    ADD CONSTRAINT file_jobs_source_id_fkey
        FOREIGN KEY (source_id) REFERENCES storage_locations(id) ON DELETE SET NULL,
    ADD CONSTRAINT file_jobs_target_id_fkey
        FOREIGN KEY (target_id) REFERENCES storage_locations(id) ON DELETE SET NULL;

CREATE UNIQUE INDEX storage_locations_identity_idx ON storage_locations(identity);
CREATE UNIQUE INDEX users_username_lower_idx ON users (LOWER(username));
CREATE INDEX image_shares_user_idx ON image_shares (user_id, created_at DESC) WHERE revoked_at IS NULL;

ALTER TABLE images
    ADD COLUMN is_favorite BOOLEAN NOT NULL DEFAULT FALSE;
CREATE INDEX images_favorite_idx
    ON images (user_id, created_at DESC)
    WHERE deleted_at IS NULL AND is_favorite;

ALTER TABLE settings
    ADD COLUMN contact_url TEXT;

CREATE TABLE album_shares (
    id UUID PRIMARY KEY,
    album_id UUID NOT NULL REFERENCES albums(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token TEXT NOT NULL UNIQUE,
    expires_at TIMESTAMPTZ,
    max_views INTEGER CHECK (max_views IS NULL OR max_views >= 1),
    view_count INTEGER NOT NULL DEFAULT 0 CHECK (view_count >= 0),
    last_viewed_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX album_shares_album_idx ON album_shares(album_id, created_at DESC);
CREATE INDEX album_shares_user_idx ON album_shares(user_id, created_at DESC) WHERE revoked_at IS NULL;
