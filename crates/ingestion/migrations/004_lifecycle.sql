CREATE TABLE ing_lifecycle_dependencies(owner_revision TEXT NOT NULL,owner_source_key TEXT NOT NULL,parent_source_key TEXT NOT NULL,parent_revision TEXT NOT NULL,PRIMARY KEY(owner_revision,parent_source_key,parent_revision));
CREATE INDEX ing_lifecycle_parent_source ON ing_lifecycle_dependencies(parent_source_key,owner_revision);
CREATE INDEX ing_lifecycle_parent_revision ON ing_lifecycle_dependencies(parent_revision,owner_revision);
CREATE TABLE ing_lifecycle_ops(operation_id TEXT PRIMARY KEY,request_hash TEXT NOT NULL);
CREATE TABLE ing_lifecycle_blobs(operation_id TEXT NOT NULL,blob_id TEXT NOT NULL,source_key TEXT NOT NULL,receipt_json TEXT NOT NULL,removed INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(operation_id,blob_id));
INSERT OR IGNORE INTO ing_lifecycle_dependencies
SELECT r.revision_id,s.source_key,
json_extract(d.value,'$.source.device_id') || ':' || json_extract(d.value,'$.source.stream_id') || ':' || json_extract(d.value,'$.source.sequence'),
json_extract(d.value,'$.source_revision.revision_id')
FROM ing_revisions r JOIN ing_sources s ON s.source_id=r.source_id,
json_each(r.view_json,'$.extensions') e,json_each(e.value,'$.dependencies') d;
