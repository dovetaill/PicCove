ALTER TABLE api_tokens
    ADD COLUMN token_prefix TEXT,
    ADD COLUMN scopes TEXT[] NOT NULL DEFAULT ARRAY['images:upload']::TEXT[]
        CHECK (
            cardinality(scopes) >= 1
            AND scopes <@ ARRAY[
                'images:upload',
                'images:read',
                'images:trash',
                'albums:read',
                'albums:create'
            ]::TEXT[]
        ),
    ADD COLUMN expires_at TIMESTAMPTZ,
    ADD COLUMN rate_limit_per_min INTEGER
        CHECK (rate_limit_per_min IS NULL OR rate_limit_per_min BETWEEN 10 AND 3600);
