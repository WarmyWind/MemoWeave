CREATE TABLE und_work_event_lookup (
    kind TEXT NOT NULL CHECK (kind IN ('previous', 'source')),
    lookup_key TEXT NOT NULL,
    known_ms INTEGER NOT NULL,
    event_id TEXT NOT NULL,
    PRIMARY KEY (kind, lookup_key, known_ms DESC, event_id)
) WITHOUT ROWID;
CREATE INDEX und_work_event_lookup_by_event ON und_work_event_lookup(event_id);

-- Outcome validation permits at most 32 links and 64 evidence references.
-- Use scalar JSON functions so the UND writer can maintain this view's index
-- without granting access to the json_each virtual table.
CREATE VIEW und_work_event_lookup_rows AS
WITH RECURSIVE positions(position) AS (
    VALUES (0) UNION ALL SELECT position + 1 FROM positions WHERE position < 63
), records AS NOT MATERIALIZED (
    SELECT event_id, known_ms,
           CASE WHEN json_valid(record_json) THEN record_json ELSE '{}' END AS document
    FROM und_work_events
)
SELECT 'previous' AS kind,
       json_extract(event.document, '$.command.links[' || position || '].previous') AS lookup_key,
       event.known_ms, event.event_id
FROM records AS event CROSS JOIN positions
WHERE position < json_array_length(event.document, '$.command.links')
  AND json_type(event.document, '$.command.links[' || position || '].previous') = 'text'
UNION ALL
SELECT 'source', lower(json_extract(event.document, '$.event.evidence[' || position || '].reference.source.device_id')) || ':' ||
                 lower(json_extract(event.document, '$.event.evidence[' || position || '].reference.source.stream_id')) || ':' ||
                 json_extract(event.document, '$.event.evidence[' || position || '].reference.source.sequence'),
       event.known_ms, event.event_id
FROM records AS event CROSS JOIN positions
WHERE position < json_array_length(event.document, '$.event.evidence')
  AND json_type(event.document, '$.event.evidence[' || position || '].reference.source.device_id') = 'text'
  AND json_type(event.document, '$.event.evidence[' || position || '].reference.source.stream_id') = 'text'
  AND json_type(event.document, '$.event.evidence[' || position || '].reference.source.sequence') = 'integer';

INSERT OR IGNORE INTO und_work_event_lookup SELECT * FROM und_work_event_lookup_rows;

CREATE TRIGGER und_work_event_lookup_insert AFTER INSERT ON und_work_events BEGIN
    INSERT OR IGNORE INTO und_work_event_lookup
        SELECT * FROM und_work_event_lookup_rows WHERE event_id = NEW.event_id;
END;

CREATE TRIGGER und_work_event_lookup_update AFTER UPDATE OF record_json, known_ms, event_id ON und_work_events BEGIN
    DELETE FROM und_work_event_lookup WHERE event_id = OLD.event_id;
    INSERT OR IGNORE INTO und_work_event_lookup
        SELECT * FROM und_work_event_lookup_rows WHERE event_id = NEW.event_id;
END;

CREATE TRIGGER und_work_event_lookup_delete AFTER DELETE ON und_work_events BEGIN
    DELETE FROM und_work_event_lookup WHERE event_id = OLD.event_id;
END;
