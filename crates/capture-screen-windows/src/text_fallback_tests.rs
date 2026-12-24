//! Explicit geometry controls; these are not native UIA capability results.
use super::*;

#[test]
fn chrome_only_uia_does_not_suppress_authorized_ocr_and_failure_stays_empty() {
    let png = png_bytes(100, 80);
    let source = record(&png);
    let mut f = frame(100, 80);
    f.regions = vec![TextRegion {
        area: PixelRect {
            left: 0,
            top: 0,
            width: 100,
            height: 12,
        },
        role: BlockRole::Chrome,
    }];
    let chrome = VisibleText {
        text: "Minimize Restore Close".into(),
        bounds: PixelRect {
            left: -499,
            top: 101,
            width: 95,
            height: 10,
        },
        origin: VisibleTextOrigin::UiaVisibleRange,
        confidence: None,
    };
    let (parser, calls, _) = stub(0);
    let doc = parser
        .parse(&source, &png, f.clone(), vec![chrome.clone()], &gate())
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(doc.blocks.len(), 1);
    assert_eq!(doc.blocks[0].origin, VisibleTextOrigin::LocalOcr);
    assert!(!doc.blocks[0].text.contains("Minimize"));
    assert!(doc.gaps.iter().any(|g| g == "uia_only_window_chrome"));
    let (parser, calls, _) = stub(1);
    let doc = parser
        .parse(&source, &png, f, vec![chrome], &gate())
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(doc.blocks.is_empty());
    assert!(doc.gaps.iter().any(|g| g == "local_ocr_unavailable"));
    assert!(doc.gaps.iter().any(|g| g == "no_visible_text_recognized"));
}

#[test]
fn chrome_only_ocr_is_a_gap_and_unknown_geometry_is_not_guessed() {
    let png = png_bytes(100, 80);
    let source = record(&png);
    let mut f = frame(100, 80);
    f.regions = vec![TextRegion {
        area: PixelRect {
            left: 0,
            top: 0,
            width: 100,
            height: 80,
        },
        role: BlockRole::Chrome,
    }];
    let (parser, _, _) = stub(0);
    let doc = parser.parse(&source, &png, f, vec![], &gate()).unwrap();
    assert!(doc.blocks.is_empty());
    assert!(doc.gaps.iter().any(|g| g == "ocr_only_window_chrome"));
    assert!(doc.gaps.iter().any(|g| g == "no_visible_text_recognized"));
    let doc = parser
        .parse(&source, &png, frame(100, 80), vec![], &gate())
        .unwrap();
    assert_eq!(doc.blocks.len(), 1);
    assert_eq!(doc.blocks[0].role, BlockRole::Unknown);
}

#[test]
#[ignore = "requires frozen SCR-005 fifty-frame manifest and actual pinned local OCR"]
fn actual_frozen_fifty_frame_fallback_quality() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let directory = root.join("artifacts/screen/scr005-fixed-final");
    assert!(
        !directory.join("ocr-results.json").exists(),
        "preserve previous runs"
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(directory.join("manifest.json")).unwrap()).unwrap();
    let rows = manifest["samples"].as_array().unwrap();
    assert_eq!(rows.len(), 50);
    let python = std::path::PathBuf::from(std::env::var_os("MEMOWEAVE_BASE_PYTHON").unwrap());
    let provider = Arc::new(LocalProvider::open(config_for_install(&root, python, "ocr")).unwrap());
    let parser = VisibleTextParser::new(provider.clone()).unwrap();
    let mut results = vec![];
    for row in rows {
        let bytes = std::fs::read(root.join(row["path"].as_str().unwrap())).unwrap();
        let input = record(&bytes);
        assert_eq!(input.content_sha256, row["sha256"].as_str().unwrap());
        let (w, h, _) = decode_png(&bytes).unwrap();
        let mut f = frame(w, h);
        f.region = serde_json::from_value(row["region"].clone()).unwrap();
        f.regions = serde_json::from_value(row["regions"].clone()).unwrap();
        let started = std::time::Instant::now();
        // Ground truth and key fields are never passed to the provider.
        let doc = parser.parse(&input, &bytes, f, vec![], &gate()).unwrap();
        results.push(serde_json::json!({"id":row["id"],"seconds":started.elapsed().as_secs_f64(),"document":doc}));
        std::fs::write(directory.join("ocr-partial.json"), serde_json::to_vec_pretty(&serde_json::json!({"model_identity":provider.model_identity(),"results":results,"complete":false})).unwrap()).unwrap();
        println!("scr005_actual_ocr={}", row["id"]);
    }
    provider.unload();
    std::fs::write(directory.join("ocr-results.json"), serde_json::to_vec_pretty(&serde_json::json!({"model_identity":provider.model_identity(),"results":results,"complete":true})).unwrap()).unwrap();
}
