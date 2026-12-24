CREATE TABLE ret_generations(generation_id TEXT PRIMARY KEY,record_json TEXT NOT NULL);
CREATE TABLE ret_generation_heads(scope_key TEXT PRIMARY KEY,generation_id TEXT NOT NULL REFERENCES ret_generations(generation_id));
CREATE TABLE ret_semantic_documents(generation_id TEXT NOT NULL REFERENCES ret_generations(generation_id),document_key TEXT NOT NULL,metadata_json TEXT NOT NULL,input_hash TEXT NOT NULL,PRIMARY KEY(generation_id,document_key));
CREATE TABLE ret_embeddings(row_id INTEGER PRIMARY KEY,generation_id TEXT NOT NULL,document_key TEXT NOT NULL,chunk_number INTEGER NOT NULL,project_id TEXT,metadata_json TEXT NOT NULL,vector BLOB NOT NULL CHECK(length(vector)=2048),UNIQUE(generation_id,document_key,chunk_number),FOREIGN KEY(generation_id,document_key) REFERENCES ret_semantic_documents(generation_id,document_key));
CREATE INDEX ret_embeddings_scope ON ret_embeddings(generation_id,project_id,row_id);
CREATE INDEX ret_embeddings_generation_row ON ret_embeddings(generation_id,row_id,project_id);
