CREATE TABLE und_work_events(event_id TEXT PRIMARY KEY,action_key TEXT NOT NULL UNIQUE,project_id TEXT,occurred_ms INTEGER,known_ms INTEGER NOT NULL,record_json TEXT NOT NULL);
CREATE INDEX und_work_events_period ON und_work_events(project_id,occurred_ms,event_id);
