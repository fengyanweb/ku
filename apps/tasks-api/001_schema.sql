-- Run once in a dedicated database as the schema owner.
BEGIN;
CREATE SCHEMA tasks_api;
REVOKE ALL ON SCHEMA tasks_api FROM PUBLIC;

-- Immutable creation receipts outlive edits and deletes. Do not grant
-- UPDATE/DELETE here to the service account.
CREATE TABLE tasks_api.receipts (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    request_id text COLLATE "C" NOT NULL UNIQUE
        CHECK (octet_length(request_id) BETWEEN 1 AND 128),
    title text NOT NULL CHECK (octet_length(title) BETWEEN 1 AND 800),
    note text CHECK (octet_length(note) <= 2000)
);

CREATE TABLE tasks_api.tasks (
    id bigint PRIMARY KEY REFERENCES tasks_api.receipts (id),
    title text NOT NULL CHECK (octet_length(title) BETWEEN 1 AND 800),
    note text CHECK (octet_length(note) <= 2000),
    version bigint NOT NULL DEFAULT 1 CHECK (version > 0)
);
COMMIT;
