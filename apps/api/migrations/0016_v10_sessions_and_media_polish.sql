ALTER TABLE sessions
    ADD COLUMN id UUID NOT NULL DEFAULT gen_random_uuid() UNIQUE,
    ADD COLUMN kind TEXT NOT NULL DEFAULT 'web'
        CHECK (kind IN ('web', 'device')),
    ADD COLUMN device_name TEXT NOT NULL DEFAULT 'Web 浏览器',
    ADD COLUMN created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    ADD COLUMN last_used_at TIMESTAMPTZ NOT NULL DEFAULT NOW();

CREATE INDEX sessions_user_idx ON sessions (user_id, last_used_at DESC, id DESC);

ALTER TABLE images
    ADD COLUMN location_manual BOOLEAN NOT NULL DEFAULT FALSE;

CREATE INDEX images_trash_expire_idx
    ON images (trashed_at, id)
    WHERE deleted_at IS NULL AND trashed_at IS NOT NULL;

ALTER TABLE albums
    ADD COLUMN cover_image_id UUID REFERENCES images(id) ON DELETE SET NULL;
