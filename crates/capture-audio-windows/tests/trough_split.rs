use memoweave_capture_audio_windows::{
    AudioPacket, FramePositionBasis, OriginalAudioFormat,
    buffer::{PacketBuffer, RawAudioBlock},
};
use zeroize::Zeroizing;

fn mono_format(sample_rate: u32) -> OriginalAudioFormat {
    OriginalAudioFormat {
        sample_rate,
        channels: 1,
        bits_per_sample: 32,
        floating_point: true,
    }
}

fn stereo_format(sample_rate: u32) -> OriginalAudioFormat {
    OriginalAudioFormat {
        sample_rate,
        channels: 2,
        bits_per_sample: 32,
        floating_point: true,
    }
}

fn build_block(
    format: OriginalAudioFormat,
    samples: Vec<f32>,
    first_frame: u64,
    first_qpc_100ns: u64,
) -> RawAudioBlock {
    let mut buf = PacketBuffer::new(format.clone()).unwrap();
    let channels = usize::from(format.channels);
    let total_frames = samples.len() / channels;
    let rate = format.sample_rate as usize;
    let mut blocks = Vec::new();
    let mut offset_frames = 0usize;
    while offset_frames < total_frames {
        let chunk_frames = (total_frames - offset_frames).min(rate);
        let s0 = offset_frames * channels;
        let s1 = (offset_frames + chunk_frames) * channels;
        let pkt = AudioPacket {
            format: format.clone(),
            samples: Zeroizing::new(samples[s0..s1].to_vec()),
            frames: chunk_frames as u32,
            device_position: first_frame + offset_frames as u64,
            qpc_100ns: Some(
                first_qpc_100ns + (offset_frames as u64 * 10_000_000 / u64::from(format.sample_rate)),
            ),
            silent: false,
            discontinuity: false,
            clipped_samples: 0,
        };
        blocks.extend(buf.push(pkt).unwrap());
        offset_frames += chunk_frames;
    }
    if let Some(tail) = buf.finish() {
        blocks.push(tail);
    }
    RawAudioBlock::merge_detached(blocks, 1).unwrap()
}

#[test]
fn split_at_quiet_trough_finds_inter_word_pause_and_preserves_exact_samples_and_qpc() {
    let rate = 16_000u32;
    let total_frames = (rate as usize) * 4; // 4.0 seconds
    // Active speech amplitude 0.25 everywhere EXCEPT an inter-word micro-pause at [3.40s .. 3.48s]
    let mut samples = vec![0.25f32; total_frames];
    let pause_start = (rate as usize) * 3400 / 1000;
    let pause_end = (rate as usize) * 3480 / 1000;
    for s in &mut samples[pause_start..pause_end] {
        *s = 0.0005;
    }
    let original_samples = samples.clone();
    let block = build_block(mono_format(rate), samples, 10_000, 50_000_000);
    assert_eq!(block.position_basis, FramePositionBasis::DeviceFramePosition);

    let (head, tail) = block.split_at_quiet_trough(1_000, 40);
    let tail = tail.expect("4s block with quiet trough in final 1s must split");

    // Split point must land cleanly inside the [3.40s .. 3.48s] pause window!
    let head_frames = head.frames() as usize;
    assert!(
        (pause_start..=pause_end).contains(&head_frames),
        "expected split inside [{pause_start}..{pause_end}], got {head_frames}"
    );

    // Exact frame, QPC, and sample conservation (zero loss, zero duplication!)
    assert_eq!(head.first_frame, 10_000);
    assert_eq!(head.end_frame, tail.first_frame);
    assert_eq!(tail.end_frame, 10_000 + total_frames as u64);
    assert_eq!(head.last_qpc_100ns, tail.first_qpc_100ns);
    assert_eq!(head.frames() + tail.frames(), total_frames as u64);

    let mut reconstructed = Vec::with_capacity(total_frames);
    reconstructed.extend_from_slice(&head.samples);
    reconstructed.extend_from_slice(&tail.samples);
    assert_eq!(reconstructed, original_samples);
}

#[test]
fn split_at_quiet_trough_preserves_stereo_channel_alignment_and_skips_short_blocks() {
    let rate = 16_000u32;
    let frames = (rate as usize) * 3; // 3.0s stereo
    let mut stereo = vec![0.20f32; frames * 2];
    let pause_start = (rate as usize) * 2500 / 1000;
    let pause_end = (rate as usize) * 2600 / 1000;
    for f in pause_start..pause_end {
        stereo[f * 2] = 0.001;
        stereo[f * 2 + 1] = 0.001;
    }
    let expected = stereo.clone();
    let block = build_block(stereo_format(rate), stereo, 0, 1_000_000);
    let (head, tail) = block.split_at_quiet_trough(1_000, 40);
    let tail = tail.expect("3s stereo block should split");
    assert_eq!(head.samples.len() % 2, 0);
    assert_eq!(tail.samples.len() % 2, 0);
    assert_eq!(head.samples.len() + tail.samples.len(), expected.len());
    let mut joined = head.samples.to_vec();
    joined.extend_from_slice(&tail.samples);
    assert_eq!(joined, expected);

    // Short 1.5s block must NOT split (passes through intact)
    let short_block = build_block(mono_format(rate), vec![0.2; rate as usize * 3 / 2], 0, 0);
    let (same, none_tail) = short_block.split_at_quiet_trough(1_000, 40);
    assert!(none_tail.is_none());
    assert_eq!(same.frames(), u64::from(rate) * 3 / 2);
}
