ALTER TABLE images
    ADD COLUMN legacy_key TEXT
    CHECK (
        legacy_key IS NULL
        OR (
            length(legacy_key) BETWEEN 3 AND 255
            AND legacy_key !~ '^/'
            AND legacy_key !~ '\.\.'
            AND legacy_key !~ '//'
            AND legacy_key !~ '/\.'
            AND legacy_key !~ '\./'
            AND legacy_key ~ '^[A-Za-z0-9_-]+/[A-Za-z0-9._/-]+\.[A-Za-z0-9]+$'
            AND lower(split_part(legacy_key, '/', 1)) NOT IN (
                'api', 'app', 'assets', 'i', 's', 'auth', 'login', 'register', 'favicon.svg', 'manifest.webmanifest'
            )
        )
    );

CREATE UNIQUE INDEX images_legacy_key_active_idx
    ON images (legacy_key)
    WHERE legacy_key IS NOT NULL AND deleted_at IS NULL;

ALTER TABLE file_jobs
    ADD COLUMN legacy_prefix TEXT,
    ADD COLUMN import_all BOOLEAN;

CREATE INDEX file_job_items_next_idx ON file_job_items(job_id, source_key)
    WHERE status IN ('queued', 'running');
