//! Bounded reads of the active generation from SQLCipher.
use super::*;
use std::{
    ops::RangeInclusive,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

const CACHE_BYTES: usize = 384 << 20;
const MAX_READERS: usize = 4;
const ROWS_PER_READER: usize = 16_384;

impl SemanticIndex {
    pub(super) fn cached_vectors(
        &self,
        query: &SemanticQuery,
        id: RunId,
        permitted_projects: &BTreeSet<Option<EntityId>>,
        sql_projects: &str,
    ) -> Result<Option<Arc<FlatVectorCache>>, RetrievalError> {
        let projects = query.query.project_hint.map(|_| permitted_projects);
        let mut cache = self.vector_cache.lock().map_err(persistence)?;
        if let Some(cache) = cache.as_ref()
            && cache.generation == id
            && cache.epochs == query.processing_epochs
            && cache.projects.as_ref().is_none_or(|cached| {
                projects.is_some_and(|requested| requested.is_subset(cached))
            })
        {
            return Ok(Some(cache.rows.clone()));
        }
        cache.take();
        let project_filter = projects.map(|_| sql_projects);
        let (count, first, last): (i64, Option<i64>, Option<i64>) = self
            .reader
            .query(|c| {
                c.query_row(
                    "SELECT count(*),min(row_id),max(row_id) FROM ret_embeddings
                     WHERE generation_id=?1 AND row_id>0
                     AND (?2 IS NULL OR COALESCE(project_id,'') IN (SELECT value FROM json_each(?2)))",
                    rusqlite::params![id.to_string(), project_filter],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
            })
            .map_err(persistence)?;
        let count = usize::try_from(count).map_err(persistence)?;
        // A single shared allowance covers the whole generation, even when
        // several readers fill it. A larger index uses the existing stream.
        if count > CACHE_BYTES / (1024 + std::mem::size_of::<VectorMetadata>() + 64) {
            return Ok(None);
        }
        let bytes = AtomicUsize::new(0);
        let load = |range| self.read_vector_range(query, id, project_filter, range, &bytes);
        let mut flat = FlatVectorCache {
            metas: Vec::new(),
            vectors: Vec::new(),
        };
        if let Some((first, last)) = first.zip(last) {
            let readers = (count / ROWS_PER_READER)
                .clamp(1, MAX_READERS)
                .min(thread::available_parallelism().map_or(1, |n| n.get()));
            let ranges = row_ranges(first, last, readers as i64);
            let Some(loaded) = read_ranges(ranges, &load)? else {
                return Ok(None);
            };
            flat = loaded;
        }
        if !self.query_live(query, id) {
            return Err(RetrievalError::Stale);
        }
        let rows = Arc::new(flat);
        *cache = Some(CachedVectors {
            generation: id,
            epochs: query.processing_epochs.clone(),
            projects: projects.cloned(),
            rows: rows.clone(),
        });
        Ok(Some(rows))
    }

    fn read_vector_range(
        &self,
        query: &SemanticQuery,
        id: RunId,
        project_filter: Option<&str>,
        range: RangeInclusive<i64>,
        bytes: &AtomicUsize,
    ) -> Result<Option<(Vec<VectorMetadata>, Vec<i16>)>, RetrievalError> {
        let generation = id.to_string();
        let mut metas = Vec::new();
        let mut vectors = Vec::new();
        let mut after = range.start() - 1;
        let mut source_permits = HashMap::new();
        loop {
            if !self.query_live(query, id) {
                return Err(RetrievalError::Stale);
            }
            if bytes.load(Ordering::Relaxed) > CACHE_BYTES {
                return Ok(None);
            }
            let page = self.reader.query(|c| c.query_map(
                "SELECT row_id,metadata_json,vector FROM ret_embeddings INDEXED BY ret_embeddings_generation_row
                 WHERE generation_id=?1 AND row_id>?2 AND row_id<=?3
                 AND (?4 IS NULL OR COALESCE(project_id,'') IN (SELECT value FROM json_each(?4)))
                 ORDER BY row_id LIMIT 512",
                rusqlite::params![generation, after, range.end(), project_filter],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Vec<u8>>(2)?)),
            )).map_err(persistence)?;
            if page.is_empty() {
                return Ok(Some((metas, vectors)));
            }
            if metas.try_reserve(page.len()).is_err() || vectors.try_reserve(page.len() * 512).is_err() {
                return Ok(None);
            }
            for (row_id, raw, vector) in page {
                after = row_id;
                let meta: VectorMetadata = serde_json::from_str(&raw).map_err(persistence)?;
                if !self.vector_source_readable(
                    &meta.reference,
                    &query.query.use_scope,
                    &mut source_permits,
                )? {
                    continue;
                }
                let row_bytes = std::mem::size_of::<VectorMetadata>() + 1024 + raw.len();
                let prior = bytes.fetch_add(row_bytes, Ordering::Relaxed);
                if prior.saturating_add(row_bytes) > CACHE_BYTES {
                    return Ok(None);
                }
                decode_vector_q15_into(&vector, &mut vectors)?;
                metas.push(meta);
            }
        }
    }
}

fn row_ranges(first: i64, last: i64, readers: i64) -> Vec<RangeInclusive<i64>> {
    let span = (last - first) / readers + 1;
    let mut start = first;
    let mut ranges = Vec::new();
    while start <= last {
        let end = last.min(start.saturating_add(span - 1));
        ranges.push(start..=end);
        if end == last {
            break;
        }
        start = end + 1;
    }
    ranges
}

fn read_ranges(
    mut ranges: Vec<RangeInclusive<i64>>,
    load: &(impl Fn(RangeInclusive<i64>) -> Result<Option<(Vec<VectorMetadata>, Vec<i16>)>, RetrievalError>
          + Sync),
) -> Result<Option<FlatVectorCache>, RetrievalError> {
    let Some(first) = ranges.pop() else {
        return Ok(Some(FlatVectorCache {
            metas: vec![],
            vectors: vec![],
        }));
    };
    if ranges.is_empty() {
        return Ok(load(first)?.map(|(metas, vectors)| FlatVectorCache { metas, vectors }));
    }
    thread::scope(|scope| {
        let mut jobs = Vec::new();
        let mut parts = Vec::new();
        for range in ranges {
            let start = *range.start();
            let worker_range = range.clone();
            if let Ok(job) = thread::Builder::new().spawn_scoped(scope, move || load(worker_range)) {
                jobs.push((start, job));
            } else {
                parts.push((start, load(range)?));
            }
        }
        parts.push((*first.start(), load(first)?));
        for (start, job) in jobs {
            parts.push((start, job.join().map_err(|_| RetrievalError::Persistence)??));
        }
        // Equal evidence locators keep their first row exactly as on the
        // sequential path. Completion order must not change that row.
        parts.sort_by_key(|(start, _)| *start);
        let mut total_metas = 0usize;
        let mut total_floats = 0usize;
        for (_, part) in &parts {
            let Some((m, v)) = part else {
                return Ok(None);
            };
            total_metas = total_metas.saturating_add(m.len());
            total_floats = total_floats.saturating_add(v.len());
        }
        let mut metas = Vec::new();
        let mut vectors = Vec::new();
        if metas.try_reserve(total_metas).is_err() || vectors.try_reserve(total_floats).is_err() {
            return Ok(None);
        }
        for (_, part) in parts {
            let Some((mut m, mut v)) = part else {
                return Ok(None);
            };
            metas.append(&mut m);
            vectors.append(&mut v);
        }
        Ok(Some(FlatVectorCache { metas, vectors }))
    })
}
