ALTER TABLE image_shares
    ALTER COLUMN expires_at DROP NOT NULL,
    ADD COLUMN max_views INTEGER CHECK (max_views IS NULL OR max_views >= 1),
    ADD COLUMN view_count INTEGER NOT NULL DEFAULT 0 CHECK (view_count >= 0),
    ADD COLUMN read_mode TEXT NOT NULL DEFAULT 'direct'
        CHECK (read_mode IN ('direct', 'confirm'));

ALTER TABLE albums
    ADD COLUMN parent_id UUID,
    ADD CONSTRAINT albums_parent_same_owner
        FOREIGN KEY (parent_id, user_id) REFERENCES albums(id, user_id),
    ADD CONSTRAINT albums_no_self_parent CHECK (parent_id IS DISTINCT FROM id);
CREATE INDEX albums_user_parent_idx ON albums(user_id, parent_id);

ALTER TABLE images
    ADD COLUMN taken_at TIMESTAMPTZ,
    ADD COLUMN location_name TEXT;
CREATE INDEX images_timeline_idx
    ON images (user_id, COALESCE(taken_at, created_at) DESC, id DESC)
    WHERE deleted_at IS NULL;

CREATE TABLE image_classifications (
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    content_hash TEXT NOT NULL,
    category TEXT NOT NULL DEFAULT 'other'
        CHECK (category IN ('people','scenery','screenshot','document','food','animal','architecture','illustration','other')),
    tags JSONB NOT NULL DEFAULT '[]'::jsonb,
    summary TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL CHECK (status IN ('pending','running','completed','failed','manual')),
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    error TEXT NOT NULL DEFAULT '',
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, content_hash)
);
CREATE INDEX image_classifications_queue_idx
    ON image_classifications(next_attempt) WHERE status = 'pending';
