use memoweave_identity::{VoiceRejection, quality::assess_quality};
use memoweave_model_gateway::SpeechSpan;
fn clean() -> Vec<f32> {
    (0..192000)
        .map(|n| {
            if (16000..176000).contains(&n) {
                (n as f32 * std::f32::consts::TAU * 200. / 16000.).sin() * 0.2
            } else {
                0.001
            }
        })
        .collect()
}
#[test]
fn vad_noise_ratio_clipping_and_explicit_overlap_review_are_independent() {
    let pcm = clean();
    let spans = [SpeechSpan {
        start_sample: 16000,
        end_sample: 176000,
    }];
    let good = assess_quality(&pcm, &spans, true).unwrap();
    assert_eq!(good.voiced_ms, 10000);
    assert!(good.snr_db.unwrap() > 30.);
    assert_eq!(good.rejection(), None);
    assert_eq!(
        assess_quality(&pcm, &spans, false).unwrap().rejection(),
        Some(VoiceRejection::QualityUnknown)
    );
    let mut clipped = pcm.clone();
    clipped[20000..40000].fill(1.);
    assert_eq!(
        assess_quality(&clipped, &spans, true).unwrap().rejection(),
        Some(VoiceRejection::Clipped)
    );
    let mut noisy = pcm;
    noisy[..16000].fill(0.2);
    noisy[176000..].fill(0.2);
    assert_eq!(
        assess_quality(&noisy, &spans, true).unwrap().rejection(),
        Some(VoiceRejection::LowSnr)
    );
    assert_eq!(
        assess_quality(
            &clean(),
            &[SpeechSpan {
                start_sample: 0,
                end_sample: 192000
            }],
            true
        )
        .unwrap()
        .rejection(),
        Some(VoiceRejection::QualityUnknown)
    );
}
#[test]
fn malformed_vad_never_yields_a_fabricated_clean_score() {
    assert!(
        assess_quality(
            &clean(),
            &[
                SpeechSpan {
                    start_sample: 10,
                    end_sample: 20
                },
                SpeechSpan {
                    start_sample: 19,
                    end_sample: 30
                }
            ],
            true
        )
        .is_err()
    );
    let mut pcm = clean();
    pcm[0] = f32::NAN;
    assert!(assess_quality(&pcm, &[], true).is_err());
}
