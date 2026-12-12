BEGIN;

CREATE TABLE IF NOT EXISTS ku_tasks (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    title text NOT NULL CHECK (octet_length(title) BETWEEN 1 AND 800)
);

-- NULL preserves existing tasks and requests that do not supply a request ID.
ALTER TABLE ku_tasks
    ADD COLUMN IF NOT EXISTS request_id text COLLATE "C"
    CHECK (octet_length(request_id) BETWEEN 1 AND 128);
CREATE UNIQUE INDEX IF NOT EXISTS ku_tasks_request_id_uidx ON ku_tasks (request_id);

COMMIT;
