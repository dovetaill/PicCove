ALTER TABLE images
    ADD COLUMN trashed_at TIMESTAMPTZ,
    ADD COLUMN scene TEXT NOT NULL DEFAULT 'both'
        CHECK (scene IN ('album', 'hosting', 'both')),
    ADD COLUMN exif_meta JSONB;

CREATE INDEX images_trash_idx
    ON images (user_id, trashed_at DESC, id DESC)
    WHERE deleted_at IS NULL AND trashed_at IS NOT NULL;

CREATE INDEX images_active_scene_timeline_idx
    ON images (user_id, scene, COALESCE(taken_at, created_at) DESC, id DESC)
    WHERE deleted_at IS NULL AND trashed_at IS NULL;

ALTER TABLE settings
    ADD COLUMN trash_retention_days INTEGER NOT NULL DEFAULT 30
        CHECK (trash_retention_days BETWEEN 1 AND 365);

CREATE TABLE album_items (
    album_id UUID NOT NULL,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    image_id UUID NOT NULL,
    added_by UUID REFERENCES users(id) ON DELETE SET NULL,
    added_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (album_id, image_id),
    FOREIGN KEY (album_id, user_id) REFERENCES albums(id, user_id) ON DELETE CASCADE,
    FOREIGN KEY (user_id, image_id) REFERENCES images(user_id, id) ON DELETE CASCADE
);

CREATE INDEX album_items_image_idx ON album_items (user_id, image_id, added_at, album_id);
CREATE INDEX album_items_album_idx ON album_items (album_id, added_at DESC, image_id DESC);

INSERT INTO album_items (album_id, user_id, image_id, added_by, added_at)
SELECT album_id, user_id, id, user_id, created_at
FROM images
WHERE album_id IS NOT NULL AND user_id IS NOT NULL
ON CONFLICT (album_id, image_id) DO NOTHING;

ALTER TABLE api_tokens
    ADD COLUMN default_scene TEXT NOT NULL DEFAULT 'hosting'
        CHECK (default_scene IN ('album', 'hosting', 'both'));

ALTER TABLE image_shares
    ADD COLUMN password_hash TEXT,
    ADD COLUMN allow_download BOOLEAN NOT NULL DEFAULT TRUE;

ALTER TABLE album_shares
    ADD COLUMN password_hash TEXT,
    ADD COLUMN allow_download BOOLEAN NOT NULL DEFAULT TRUE;
