CREATE TABLE tsk_outcome_operations(operation_id TEXT PRIMARY KEY,request_hash TEXT NOT NULL,receipt_json TEXT NOT NULL);
CREATE TABLE tsk_reminder_plans(reminder_key TEXT PRIMARY KEY,task_id TEXT NOT NULL,generation INTEGER NOT NULL,scheduled_ms INTEGER NOT NULL,state TEXT NOT NULL,record_json TEXT NOT NULL);
CREATE INDEX tsk_reminder_tasks ON tsk_reminder_plans(task_id,generation);
