CREATE TABLE idn_identity_heads(segment_key TEXT PRIMARY KEY,source_key TEXT NOT NULL,number INTEGER NOT NULL,record_json TEXT NOT NULL);
CREATE INDEX idn_identity_sources ON idn_identity_heads(source_key);
CREATE TABLE idn_identity_history(segment_key TEXT NOT NULL,number INTEGER NOT NULL,record_json TEXT NOT NULL,PRIMARY KEY(segment_key,number));
CREATE TABLE idn_identity_operations(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL,receipt_json TEXT NOT NULL);
CREATE TABLE idn_identity_denials(source_key TEXT PRIMARY KEY);
