---
name: memoweave-kb-eval
description: >-
  Use this skill when evaluating or improving MemoWeave knowledge-base retrieval,
  temporal anchoring, entity/graph deduplication, or memory recall quality.
---

# MemoWeave Knowledge Base & Retrieval Evaluation Runbook

## 1. Baseline Regression Metric (`EVAL50`)

Run the zero-API deterministic 50-query benchmark via:
`python tools/build/run.py cargo test --locked -p memoweave-app-runtime --lib -- r33_realistic_50_query_multiturn_longdoc_neural_eval --nocapture`

Baseline guardrails (do not regress):
- `Recall@5 == 1.0000`
- `MRR >= 0.84`
- `FP rate == 0.0000`
- `p95 latency <= 50ms`

## 2. Breaking Benchmark Saturation (`EVAL-Hard` Protocol)

Because `EVAL50` is already saturated at `Recall@5 = 1.0000`, never rely on it alone when modifying retrieval, ranking, graph linking, or temporal filtering. Always validate against adversarial categories:

1. **Temporal Supersession**: Same project/topic updated across multiple months — recency queries ("近期在推进什么") must surface the latest work and exclude historical archive imports, while explicit historical queries ("2026年3月做了什么") must still retrieve the archive accurately.
2. **Negation & Retraction**: Later decision cancels or reverses an earlier plan — top evidence must reflect the superseding decision rather than obsolete notes.
3. **Noisy ASR / Homophone Queries**: Mis-transcribed proper nouns, mixed Chinese/English technical terms, and colloquial spoken fragments.
4. **Multi-Hop Cross-Source Synthesis**: Connecting an imported document, a spoken meeting transcript, and a voice bookmark across the same project cluster.
5. **Near-Miss Unanswerable Traps**: Queries sharing keywords/entities with stored docs where the specific asked fact does NOT exist — must abstain (`FP = 0`) instead of hallucinating.

## 3. Sampling & Cost Discipline

- When evaluating against live LLM judges or large corpora, sample ~50 stratified queries per iteration rather than burning the full corpus on every micro-tweak; rotate seed/holdout partitions across milestones to prevent overfitting.
- Record metric deltas (Recall@5, MRR, FP rate, temporal accuracy, p95 latency) before and after any ranking or indexing change.
