use memoweave_retrieval::{
    index_generation::{GenerationDocument, GenerationPlan},
    semantic::VectorMetadata,
};
use memoweave_storage::{CommandSpec, Storage};
use serde_json::json;

/// Populate a generated index with finite, normalized test vectors. Retrieval
/// and permission filtering use the real provider paths during measurements.
pub fn populate(
    db: &Storage,
    plan: &GenerationPlan,
    documents: &[GenerationDocument],
    seed_vectors: &[Vec<u8>],
) {
    let dimension = plan.space.dimension as usize;
    let writer = db.module_writer("RET").unwrap();
    let generation = plan.generation.to_string();
    let mut vector = Vec::with_capacity(dimension * 4);
    for (batch_index, batch) in documents.chunks(500).enumerate() {
        let command = CommandSpec {
            idempotency_key: format!("fixture:vector-scale:{generation}:{batch_index}"),
            input_hash: format!("{batch_index:064x}"),
            epochs: plan.processing_epochs.clone(),
            compare_and_swap: vec![],
        };
        writer.command(&command, || Ok(()), |tx| {
            for (index, document) in batch.iter().enumerate() {
                let metadata = VectorMetadata {
                    document_key: document.key.clone(), reference: document.reference.clone(),
                    project: document.project, token_count: 16,
                };
                let ordinal = batch_index * 500 + index;
                let bytes = if seed_vectors.is_empty() {
                    let coordinate = ordinal % dimension;
                    vector.clear();
                    for offset in 0..dimension {
                        vector.extend_from_slice(&(if offset == coordinate { 1f32 } else { 0f32 }).to_le_bytes());
                    }
                    vector.as_slice()
                } else {
                    seed_vectors[ordinal % seed_vectors.len()].as_slice()
                };
                tx.execute("INSERT INTO ret_semantic_documents VALUES(?1,?2,?3,?4)",
                    rusqlite::params![generation, document.key, serde_json::to_string(document).unwrap(), format!("{index:064x}")])?;
                tx.execute("INSERT INTO ret_embeddings(generation_id,document_key,chunk_number,project_id,metadata_json,vector) VALUES(?1,?2,0,?3,?4,?5)",
                    rusqlite::params![generation, document.key, document.project.map(|project| project.to_string()), serde_json::to_string(&metadata).unwrap(), bytes])?;
            }
            Ok(json!({"fixture_batch":batch_index}))
        }).unwrap();
    }
}
