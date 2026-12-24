CREATE TABLE idn_profiles(
    profile_id TEXT PRIMARY KEY,
    person_id TEXT NOT NULL UNIQUE,
    current_json TEXT NOT NULL
);
CREATE TABLE idn_profile_history(
    profile_id TEXT NOT NULL,
    number INTEGER NOT NULL,
    profile_json TEXT NOT NULL,
    PRIMARY KEY(profile_id,number)
);
CREATE TABLE idn_samples(
    sample_id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL,
    source_key TEXT NOT NULL,
    sample_key TEXT NOT NULL UNIQUE,
    record_json TEXT NOT NULL,
    blob_json TEXT
);
CREATE INDEX idn_samples_profile ON idn_samples(profile_id);
CREATE INDEX idn_samples_source ON idn_samples(source_key);
CREATE TABLE idn_receipts(
    operation_id TEXT PRIMARY KEY,
    input_hash TEXT NOT NULL,
    receipt_json TEXT NOT NULL
);
