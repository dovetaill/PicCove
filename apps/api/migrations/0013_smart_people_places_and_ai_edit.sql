ALTER TABLE images ADD CONSTRAINT images_user_id_id_key UNIQUE (user_id, id);

ALTER TABLE settings
    ADD COLUMN geocoder JSONB NOT NULL DEFAULT '{}'::jsonb,
    ADD COLUMN face_config JSONB NOT NULL DEFAULT '{}'::jsonb;

ALTER TABLE ai_messages
    ADD COLUMN input_mode TEXT NOT NULL DEFAULT 'auto'
        CHECK (input_mode IN ('auto', 'none', 'image', 'mask')),
    ADD COLUMN has_mask BOOLEAN NOT NULL DEFAULT FALSE,
    ADD CONSTRAINT ai_messages_mode_relation_check CHECK (
        (input_mode <> 'none' OR (reference_id IS NULL AND NOT had_reference AND NOT has_mask))
        AND (input_mode NOT IN ('image', 'mask') OR had_reference)
        AND (input_mode = 'mask' OR NOT has_mask)
    );

CREATE TABLE ai_message_masks (
    message_id UUID PRIMARY KEY REFERENCES ai_messages(id) ON DELETE CASCADE,
    mask_png BYTEA NOT NULL
);

CREATE TABLE people (
    id UUID PRIMARY KEY,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    model_rev TEXT NOT NULL,
    name TEXT,
    hidden BOOLEAN NOT NULL DEFAULT FALSE,
    cover_face_id UUID,
    sum_vec BYTEA NOT NULL,
    sample_count INTEGER NOT NULL DEFAULT 0 CHECK (sample_count >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (user_id, id)
);
CREATE INDEX people_user_count_idx ON people(user_id, hidden, sample_count DESC, updated_at DESC);

CREATE TABLE face_scans (
    user_id UUID NOT NULL,
    image_id UUID NOT NULL,
    model_rev TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'running', 'completed', 'failed')),
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    error TEXT NOT NULL DEFAULT '',
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, image_id),
    FOREIGN KEY (user_id, image_id) REFERENCES images(user_id, id) ON DELETE CASCADE
);
CREATE INDEX face_scans_queue_idx ON face_scans(next_attempt) WHERE status = 'pending';

CREATE TABLE image_faces (
    id UUID PRIMARY KEY,
    user_id UUID NOT NULL,
    image_id UUID NOT NULL,
    face_index SMALLINT NOT NULL,
    bbox REAL[] NOT NULL CHECK (cardinality(bbox) = 4),
    score REAL NOT NULL,
    embedding BYTEA NOT NULL,
    person_id UUID,
    decision TEXT NOT NULL DEFAULT 'auto'
        CHECK (decision IN ('auto', 'manual', 'ignored')),
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    UNIQUE (user_id, image_id, face_index),
    FOREIGN KEY (user_id, image_id) REFERENCES face_scans(user_id, image_id) ON DELETE CASCADE,
    FOREIGN KEY (user_id, person_id) REFERENCES people(user_id, id) ON DELETE SET NULL,
    CHECK (decision <> 'ignored' OR person_id IS NULL)
);
CREATE INDEX image_faces_person_idx ON image_faces(user_id, person_id, image_id) WHERE person_id IS NOT NULL;

CREATE TABLE image_places (
    user_id UUID NOT NULL,
    image_id UUID NOT NULL,
    status TEXT NOT NULL
        CHECK (status IN ('stripped', 'no_gps', 'offline_only', 'pending', 'running', 'completed', 'failed')),
    gps_lat DOUBLE PRECISION,
    gps_lon DOUBLE PRECISION,
    country TEXT,
    province TEXT,
    city TEXT,
    district TEXT,
    street TEXT,
    place_path TEXT,
    source TEXT NOT NULL DEFAULT 'offline',
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    error TEXT NOT NULL DEFAULT '',
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (user_id, image_id),
    FOREIGN KEY (user_id, image_id) REFERENCES images(user_id, id) ON DELETE CASCADE,
    CHECK (status <> 'stripped' OR (
        gps_lat IS NULL AND gps_lon IS NULL AND country IS NULL
        AND province IS NULL AND city IS NULL AND district IS NULL
        AND street IS NULL AND place_path IS NULL
    ))
);
CREATE INDEX image_places_hierarchy_idx ON image_places(user_id, city, district, street) WHERE city IS NOT NULL;
CREATE INDEX image_places_path_idx ON image_places(user_id, place_path) WHERE place_path IS NOT NULL;
CREATE INDEX image_places_queue_idx ON image_places(next_attempt) WHERE status = 'pending';

INSERT INTO image_places (user_id, image_id, status, city, place_path, source)
SELECT user_id, id, 'offline_only', location_name, location_name, 'legacy'
FROM images
WHERE location_name IS NOT NULL AND deleted_at IS NULL
ON CONFLICT DO NOTHING;

CREATE TABLE geo_cache (
    provider_profile TEXT NOT NULL,
    lat_cell INTEGER NOT NULL,
    lon_cell INTEGER NOT NULL,
    country TEXT,
    province TEXT,
    city TEXT,
    district TEXT,
    street TEXT,
    expires_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (provider_profile, lat_cell, lon_cell)
);
CREATE INDEX geo_cache_expires_idx ON geo_cache(expires_at);
