CREATE TABLE idn_voice_profile_denials(profile_id TEXT PRIMARY KEY);
CREATE TABLE idn_voice_source_denials(source_key TEXT PRIMARY KEY,all_artifacts INTEGER NOT NULL);
CREATE TABLE idn_voice_operations(operation_id TEXT PRIMARY KEY,input_hash TEXT NOT NULL,receipt_json TEXT NOT NULL);
CREATE TABLE idn_voice_pending_blobs(sha256 TEXT PRIMARY KEY,blob_json TEXT NOT NULL);
