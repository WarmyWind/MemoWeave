use memoweave_domain::*;
use memoweave_ingestion::*;

fn evidence(locator: EvidenceLocator) -> EvidenceRef {
    EvidenceRef {
        source: SourceRef {
            device_id: DeviceId::new(),
            stream_id: StreamId::new(),
            sequence: 3,
        },
        source_revision: RevisionRef {
            entity_id: EntityId::new(),
            revision_id: RevisionId::new(),
            number: 2,
        },
        locator,
    }
}
#[test]
fn audio_screen_document_and_confirmation_keep_versioned_native_positions() {
    let locators = vec![
        EvidenceLocator::Audio {
            start_sample: 16000,
            end_sample: 32000,
            sample_rate: 16000,
            channel: 0,
        },
        EvidenceLocator::Screen {
            left: 10,
            top: 20,
            width: 300,
            height: 100,
            image_width: 640,
            image_height: 480,
        },
        EvidenceLocator::Text {
            unit: DocumentUnit::DocxParagraph {
                paragraph_zero_based: 7,
            },
            start_char: 0,
            end_char: 10,
        },
        EvidenceLocator::Text {
            unit: DocumentUnit::UserStatement,
            start_char: 0,
            end_char: 5,
        },
    ];
    for locator in locators {
        let input = evidence(locator);
        input.validate().unwrap();
        let output: EvidenceRef =
            serde_json::from_slice(&serde_json::to_vec(&input).unwrap()).unwrap();
        assert_eq!(input, output);
        assert_eq!(output.source_revision.number, 2);
        let view = RepresentationView {
            source: input.source.clone(),
            revision: input.source_revision.clone(),
            units: vec![
                ParsedUnit {
                    unit: DocumentUnit::DocxParagraph {
                        paragraph_zero_based: 7,
                    },
                    text: "零一二三四五六七八九十".into(),
                    audio_range: None,
                },
                ParsedUnit {
                    unit: DocumentUnit::UserStatement,
                    text: "用户确认交付".into(),
                    audio_range: None,
                },
            ],
            gaps: vec![],
            extensions: vec![],
            audio_layout: Some(AudioLayout {
                samples_per_channel: 64000,
                sample_rate: 16000,
                channels: 1,
            }),
            image_layout: Some(ImageLayout {
                width: 640,
                height: 480,
            }),
        };
        let text = resolve_position(&output, &view).unwrap();
        if let EvidenceLocator::Text {
            unit: DocumentUnit::DocxParagraph { .. },
            ..
        } = input.locator
        {
            assert_eq!(text.as_deref(), Some("零一二三四五六七八九"));
        }
        let mut other = output;
        other.source_revision.number += 1;
        assert!(resolve_position(&other, &view).is_err());
    }
    let text = serde_json::to_string(&evidence(EvidenceLocator::Text {
        unit: DocumentUnit::DocxParagraph {
            paragraph_zero_based: 7,
        },
        start_char: 0,
        end_char: 10,
    }))
    .unwrap();
    assert!(!text.contains("page"));
}
#[test]
fn independent_availability_and_device_stream_identities_are_retained() {
    let status = SourceAvailability {
        raw: Availability::Unavailable {
            reason: UnavailableReason::Expired,
        },
        transcript: Availability::Available,
        excerpt: Availability::Available,
        image: Availability::Unavailable {
            reason: UnavailableReason::NotCollected,
        },
    };
    let round: SourceAvailability =
        serde_json::from_slice(&serde_json::to_vec(&status).unwrap()).unwrap();
    assert_eq!(round, status);
    assert_ne!(round.raw, round.transcript);
    let input = evidence(EvidenceLocator::Text {
        unit: DocumentUnit::Text,
        start_char: 0,
        end_char: 1,
    });
    let mut other = input.source.clone();
    assert_eq!(input.source.idempotency_key(), other.idempotency_key());
    other.device_id = DeviceId::new();
    assert_ne!(input.source.idempotency_key(), other.idempotency_key());
}
#[test]
fn invalid_regions_pages_and_reversed_audio_are_rejected() {
    for locator in [
        EvidenceLocator::Audio {
            start_sample: 10,
            end_sample: 9,
            sample_rate: 16000,
            channel: 0,
        },
        EvidenceLocator::Text {
            unit: DocumentUnit::PdfPage { page_one_based: 0 },
            start_char: 0,
            end_char: 1,
        },
        EvidenceLocator::Screen {
            left: u32::MAX,
            top: 0,
            width: 1,
            height: 1,
            image_width: 640,
            image_height: 480,
        },
    ] {
        assert!(evidence(locator).validate().is_err());
    }
}
