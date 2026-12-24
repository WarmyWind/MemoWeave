CREATE TABLE ret_search_documents(rowid INTEGER PRIMARY KEY AUTOINCREMENT,document_key TEXT NOT NULL UNIQUE,source_key TEXT NOT NULL,project_key TEXT NOT NULL,document_json TEXT NOT NULL);
CREATE INDEX ret_documents_sources ON ret_search_documents(source_key);
CREATE INDEX ret_documents_projects ON ret_search_documents(project_key);
CREATE VIRTUAL TABLE ret_fulltext USING fts5(tokens,content='',contentless_delete=1);
CREATE TABLE ret_exact_terms(document_key TEXT NOT NULL,term TEXT NOT NULL,start_char INTEGER NOT NULL,end_char INTEGER NOT NULL,kind TEXT NOT NULL);
CREATE INDEX ret_terms_literal ON ret_exact_terms(term,document_key);
CREATE TABLE ret_index_operations(operation_id TEXT PRIMARY KEY,request_hash TEXT NOT NULL,receipt_json TEXT NOT NULL);
