use memoweave_speech::*;
use serde_json::{Value, json};

#[test]
fn sample_exact_fixtures_and_padding_never_own_voice_twice() {
    let fixtures: Value =
        serde_json::from_str(include_str!("../../../specs/speech/segment-fixtures.json")).unwrap();
    for case in fixtures["cases"].as_array().unwrap() {
        let mut segmenter = Segmenter::default();
        let mut results = vec![];
        let mut at = 0;
        for run in case["runs"].as_array().unwrap() {
            for _ in 0..run[0].as_u64().unwrap() {
                results.extend(
                    segmenter
                        .push(VadFrame {
                            start_sample: at,
                            valid_samples: 512,
                            probability: run[1].as_f64().unwrap() as f32,
                        })
                        .unwrap(),
                );
                at += 512;
            }
        }
        if let Some(partial) = case.get("final_partial") {
            results.extend(
                segmenter
                    .push(VadFrame {
                        start_sample: at,
                        valid_samples: partial[0].as_u64().unwrap() as u32,
                        probability: partial[1].as_f64().unwrap() as f32,
                    })
                    .unwrap(),
            );
        }
        results.extend(segmenter.finish().unwrap());
        let actual: Vec<Value> = results
            .iter()
            .map(|x| {
                json!([
                    x.core_start,
                    x.core_end,
                    x.input_start,
                    x.input_end,
                    x.forced_split,
                    x.quality
                ])
            })
            .collect();
        assert_eq!(json!(actual), case["expected"], "{}", case["id"]);
        for segment in &results {
            assert!(segment.input_end - segment.input_start <= 480000);
            assert!(
                segment.input_start <= segment.core_start && segment.input_end >= segment.core_end
            )
        }
        assert!(
            results
                .windows(2)
                .all(|pair| pair[0].core_end <= pair[1].core_start)
        );
    }
    println!("sample_exact_segment_fixtures=13 tolerance_samples=0");
}
#[test]
fn arbitrary_pcm_blocks_preserve_exact_samples_and_reject_discontinuities() {
    let original: Vec<f32> = (0..1801).map(|i| (i as f32).sin()).collect();
    let mut assembler = FrameAssembler::default();
    let mut frames = vec![];
    for block in original.chunks(137) {
        frames.extend(assembler.push(block).unwrap())
    }
    frames.extend(assembler.finish().unwrap());
    let assembled: Vec<f32> = frames
        .iter()
        .flat_map(|x| x.samples[..x.valid_samples as usize].iter().copied())
        .collect();
    assert_eq!(assembled, original);
    assert_eq!(frames.last().unwrap().valid_samples, 265);
    assert!(
        frames.last().unwrap().samples[265..]
            .iter()
            .all(|x| *x == 0.0)
    );
    assert!(assembler.push(&[]).is_err());
    assert!(assembler.finish().is_err());
    let mut segmenter = Segmenter::default();
    assert!(
        segmenter
            .push(VadFrame {
                start_sample: 512,
                valid_samples: 512,
                probability: 0.8
            })
            .is_err()
    );
    assert!(
        segmenter
            .push(VadFrame {
                start_sample: 0,
                valid_samples: 512,
                probability: f32::NAN
            })
            .is_err()
    );
    segmenter
        .push(VadFrame {
            start_sample: 0,
            valid_samples: 123,
            probability: 0.8,
        })
        .unwrap();
    assert!(
        segmenter
            .push(VadFrame {
                start_sample: 123,
                valid_samples: 512,
                probability: 0.8
            })
            .is_err()
    );
}
