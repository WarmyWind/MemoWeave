use memoweave_retrieval::semantic::text_chunks;
#[test]
fn large_unicode_document_retains_tail_with_bounded_overlapping_chunks() {
    let text = format!(
        "{}TAIL_BOUNDARY_739.25",
        "真实工作资料 😀，明确的性能控制。".repeat(50000)
    );
    assert!(text.len() > 1 << 20 && text.len() < 4 << 20);
    let chunks = text_chunks(&text, 480).unwrap();
    assert!(chunks.len() <= 4096);
    assert!(chunks.iter().all(|(start, end, value)| end > start
        && end - start <= 480
        && value.chars().count() == (end - start) as usize));
    assert!(chunks.last().unwrap().2.ends_with("TAIL_BOUNDARY_739.25"));
    assert_eq!(chunks.last().unwrap().1 as usize, text.chars().count());
    for adjacent in chunks.windows(2) {
        assert!(adjacent[1].0 < adjacent[0].1);
        assert!(adjacent[1].1 > adjacent[0].1);
    }
}
#[test]
fn oversize_and_chunk_budget_limits_are_still_closed() {
    assert!(text_chunks(&"x".repeat((4 << 20) + 1), 480).is_err());
    assert!(text_chunks(&"x".repeat(2 << 20), 480).is_err());
    assert!(text_chunks("valid text", 481).is_err());
    assert_eq!(
        text_chunks(&"x".repeat(480 + 4095 * 440), 480)
            .unwrap()
            .len(),
        4096
    );
    assert!(text_chunks(&"x".repeat(480 + 4095 * 440 + 1), 480).is_err());
}
