use super::*;
struct ScopeChecked<'a> {
    inner: &'a FixtureEmbedding,
    wanted: UseScope,
}
impl ModelProvider for ScopeChecked<'_> {
    fn capability(&self) -> Capability {
        self.inner.capability()
    }
    fn model_identity(&self) -> &str {
        self.inner.model_identity()
    }
    fn infer(&self, r: &InferenceRequest) -> std::result::Result<InferenceResult, InferenceError> {
        assert_eq!(r.use_scope, self.wanted);
        self.inner.infer(r)
    }
}
#[test]
fn a_run_only_query_can_read_ltm_index_while_its_embedding_job_remains_run_only() {
    let temp = tempfile::tempdir().unwrap();
    let s = Setup::new(temp.path());
    let provider = FixtureEmbedding::new(&space().model_identity, 480);
    let doc = s.document("historical-budget", "预算核对资料", 0, UseScope::LongTerm);
    let plan = s.plan(std::slice::from_ref(&doc), UseScope::LongTerm, space());
    s.index.begin(plan.clone()).unwrap();
    s.insert(&plan, &doc, &provider);
    s.index
        .activate(plan.generation, &UseScope::LongTerm)
        .unwrap();
    let scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    let mut q = s.query("预算核对", Some(0), UseScope::LongTerm);
    q.query_source = common::source(&s.sources, "预算核对", 13, scope.clone());
    q.input_use_scope = Some(scope.clone());
    q.operation_use_scope = Some(scope.clone());
    let bound = ScopeChecked {
        inner: &provider,
        wanted: scope.clone(),
    };
    let hits = s.index.search(&q, &bound).unwrap();
    assert_eq!(hits.hits.len(), 1);
    assert_eq!(
        s.sources
            .current(&doc.reference.source, &UseScope::LongTerm)
            .unwrap()
            .use_scope,
        UseScope::LongTerm
    );
    let calls = provider.calls.load(Ordering::SeqCst);
    q.operation_use_scope = Some(UseScope::LongTerm);
    assert!(s.index.search(&q, &bound).is_err());
    q.operation_use_scope = Some(UseScope::RunOnly {
        run_id: RunId::new(),
    });
    assert!(s.index.search(&q, &bound).is_err());
    assert_eq!(provider.calls.load(Ordering::SeqCst), calls);
}
