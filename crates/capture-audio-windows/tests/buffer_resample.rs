use memoweave_capture_audio_windows::{buffer::*, resample::*, *};
use zeroize::Zeroizing;
fn format(rate: u32, channels: u16) -> OriginalAudioFormat {
    OriginalAudioFormat {
        sample_rate: rate,
        channels,
        bits_per_sample: 32,
        floating_point: true,
    }
}
fn packet(rate: u32, start: u64, samples: Vec<f32>, channels: u16) -> AudioPacket {
    AudioPacket {
        format: format(rate, channels),
        frames: (samples.len() / channels as usize) as u32,
        samples: Zeroizing::new(samples),
        device_position: start,
        qpc_100ns: Some(start * 10_000_000 / u64::from(rate)),
        discontinuity: false,
        silent: false,
        clipped_samples: 0,
    }
}
#[test]
fn blocked_sink_has_thirty_seconds_including_all_inflight_blocks_and_exact_loss_range() {
    let mut buffer = PacketBuffer::new(format(16000, 1)).unwrap();
    let budget = buffer.budget();
    let mut blocked = Vec::new();
    for second in 0..60 {
        blocked.extend(
            buffer
                .push(packet(16000, second * 16000, vec![0.1; 16000], 1))
                .unwrap(),
        )
    }
    assert_eq!(blocked.len(), 3);
    assert_eq!(budget.usage().frames, 480000);
    assert_eq!(budget.usage().peak_frames, 480000);
    let gaps = buffer.drain_gaps();
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].reason, GapReason::Backpressure);
    assert_eq!(gaps[0].first_frame, 480000);
    assert_eq!(gaps[0].end_frame, Some(960000));
    drop(blocked.remove(0));
    assert_eq!(budget.usage().frames, 320000);
    buffer
        .push(packet(16000, 960000, vec![0.1; 16000], 1))
        .unwrap();
    let resumed = buffer.finish().unwrap();
    assert_eq!(resumed.first_frame, 960000);
    assert_eq!(resumed.frames(), 16000);
    drop((resumed, blocked, buffer));
    assert_eq!(budget.usage().frames, 0);
    assert_eq!(budget.usage().bytes, 0);
}
#[test]
fn process_loopback_zero_device_positions_keep_qpc_order_and_reveal_missing_time() {
    let route = AudioRoute::ProcessTree {
        process_id: 10,
        process_created_100ns: "123".into(),
    };
    let mut buffer = PacketBuffer::for_route(format(44100, 2), &route).unwrap();
    for index in 0..100 {
        let mut value = packet(44100, 0, vec![0.1; 882], 2);
        value.qpc_100ns = Some(10_000_000 + index * 100_000);
        buffer.push(value).unwrap();
    }
    let mut after_gap = packet(44100, 0, vec![0.1; 882], 2);
    after_gap.qpc_100ns = Some(21_000_000);
    let first = buffer.push(after_gap).unwrap().pop().unwrap();
    assert_eq!(first.frames(), 44100);
    assert_eq!(
        first.position_basis,
        FramePositionBasis::QpcRelativeRoundedFrames
    );
    assert_eq!(first.first_raw_device_position, 0);
    assert_eq!(first.last_raw_device_position, 0);
    let gaps = buffer.drain_gaps();
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].first_frame, 44100);
    assert_eq!(gaps[0].end_frame, Some(48510));
}

#[test]
fn actual_route_buffers_across_the_nominal_cut_until_the_quiet_tail() {
    let rate = 16_000;
    let route = AudioRoute::ProcessTree {
        process_id: 10,
        process_created_100ns: "123".into(),
    };
    let mut buffer = PacketBuffer::for_route(format(rate, 1), &route).unwrap();
    for second in 0..11 {
        let level = if second < 8 { 0. } else { 0.2 };
        let blocks = buffer
            .push(packet(
                rate,
                second * u64::from(rate),
                vec![level; rate as usize],
                1,
            ))
            .unwrap();
        if second == 8 {
            let [prefix] = blocks.as_slice() else {
                panic!("expected retained quiet prefix")
            };
            assert_eq!((prefix.first_frame, prefix.end_frame), (0, 128_000));
            assert!(prefix.samples.iter().all(|sample| *sample == 0.));
        } else {
            assert!(blocks.is_empty());
        }
    }
    let pause = 14_720;
    let next_voiced_frame = 11 * u64::from(rate) + pause;
    assert!(
        buffer
            .push(packet(
                rate,
                11 * u64::from(rate),
                vec![0.; pause as usize],
                1
            ))
            .unwrap()
            .is_empty()
    );
    assert!(
        buffer
            .push(packet(rate, next_voiced_frame, vec![0.2; 8_000], 1))
            .unwrap()
            .is_empty()
    );
    let tail = buffer
        .push(packet(
            rate,
            next_voiced_frame + 8_000,
            vec![0.; rate as usize],
            1,
        ))
        .unwrap();
    assert_eq!(tail.len(), 1);
    let block = &tail[0];
    assert_eq!(block.first_frame, 128_000);
    assert_eq!(block.end_frame, 214_720);
    assert_eq!(block.last_qpc_100ns, Some(134_200_000));
    assert_eq!(
        block.samples[..48_000]
            .iter()
            .filter(|sample| **sample == 0.2)
            .count(),
        48_000
    );
    assert_eq!(block.samples[62_720..70_720], [0.2; 8_000]);
    assert!(
        buffer
            .push(packet(rate, block.end_frame, vec![0.; rate as usize], 1))
            .unwrap()
            .is_empty()
    );
    let next = buffer.finish().unwrap();
    assert_eq!(next.first_frame, block.end_frame);
    assert_eq!(next.end_frame, 230_720);
    assert!(buffer.drain_gaps().is_empty());
}

#[test]
fn recorded_speech_keeps_its_full_budget_after_nine_seconds_of_silence() {
    let rate = 16_000;
    let mut buffer = PacketBuffer::for_route(
        format(rate, 1),
        &AudioRoute::ProcessTree {
            process_id: 10,
            process_created_100ns: "123".into(),
        },
    )
    .unwrap();
    let mut blocks = Vec::new();
    for second in 0..17 {
        let level = if (9..16).contains(&second) { 0.2 } else { 0. };
        let mut input = packet(
            rate,
            second * u64::from(rate),
            vec![level; rate as usize],
            1,
        );
        input.discontinuity = second == 9;
        blocks.extend(buffer.push(input).unwrap());
    }
    let [quiet, speech] = blocks.as_slice() else {
        panic!("expected two continuous original blocks")
    };
    assert_eq!((quiet.frames(), speech.frames()), (144_000, 128_000));
    assert_eq!(quiet.end_frame, speech.first_frame);
    assert_eq!(quiet.last_qpc_100ns, speech.first_qpc_100ns);
    assert_eq!(
        (quiet.discontinuity_flags, speech.discontinuity_flags),
        (0, 1)
    );
    assert_eq!(
        speech.samples.iter().filter(|value| **value == 0.2).count(),
        112_000
    );
    let [gap] = buffer.drain_gaps().try_into().unwrap();
    assert_eq!(gap.reason, GapReason::DeviceDiscontinuity);
    assert_eq!(gap.first_frame, 144_000);
    assert_eq!(gap.end_frame, None);
}

#[test]
fn native_active_blocks_stay_under_the_fixed_pcm_budget() {
    let rate = 16_000;
    let route = AudioRoute::ProcessTree {
        process_id: 10,
        process_created_100ns: "123".into(),
    };
    let mut buffer = PacketBuffer::for_route(format(rate, 1), &route).unwrap();
    let budget = buffer.budget();
    let mut blocked = vec![];
    for second in 0..34 {
        blocked.extend(
            buffer
                .push(packet(
                    rate,
                    second * u64::from(rate),
                    vec![0.2; rate as usize],
                    1,
                ))
                .unwrap(),
        );
    }
    assert_eq!(
        blocked
            .iter()
            .map(RawAudioBlock::frames)
            .collect::<Vec<_>>(),
        [240_000, 240_000]
    );
    assert_eq!(budget.usage().peak_frames, 480_000);
    let gaps = buffer.drain_gaps();
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0].first_frame, 480_000);
    assert_eq!(gaps[0].end_frame, Some(544_000));
    assert_eq!(gaps[0].reason, GapReason::Backpressure);
    drop(blocked);
    assert_eq!(budget.usage().frames, 0);
}
#[test]
fn native_gap_splits_a_source_and_flag_without_position_evidence_does_not_invent_a_length() {
    let mut buffer = PacketBuffer::new(format(16000, 1)).unwrap();
    buffer.push(packet(16000, 0, vec![0.2; 16000], 1)).unwrap();
    let mut second = packet(16000, 32000, vec![0.2; 16000], 1);
    second.discontinuity = true;
    let first = buffer.push(second).unwrap().pop().unwrap();
    let last = buffer.finish().unwrap();
    assert_eq!(first.end_frame, 16000);
    assert_eq!(last.first_frame, 32000);
    let gaps = buffer.drain_gaps();
    assert_eq!(gaps.len(), 2);
    assert_eq!(gaps[0].end_frame, Some(32000));
    assert!(gaps[1].end_frame.is_none());
}
#[test]
fn pulse_alignment_duration_native_channels_and_antialiasing_are_preserved() {
    for rate in [16000u32, 44100, 48000, 96000] {
        let mut input = vec![0f32; rate as usize * 2];
        input[rate as usize] = 0.5;
        input[rate as usize + 1] = 0.5;
        let mut buffer = PacketBuffer::new(format(rate, 2)).unwrap();
        buffer.push(packet(rate, 37, input, 2)).unwrap();
        let block = buffer.finish().unwrap();
        let mut dsp = BlockResampler::new(rate).unwrap();
        let model = dsp.process(&block).unwrap();
        assert_eq!(model.mono.len(), 16000);
        assert_eq!(model.global_start_sample, 37 * 16000 / u64::from(rate));
        let peak = model
            .mono
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
            .unwrap()
            .0;
        assert!(peak.abs_diff(8000) <= 3, "rate={rate} peak={peak}");
        let wav = native_wav(&block).unwrap();
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize + 8,
            wav.len()
        );
        assert_eq!(wav.len(), 56 + block.samples.len() * 4);
    }
    let mut dsp = BlockResampler::new(48000).unwrap();
    let mut rms = Vec::new();
    for frequency in [1000f32, 12000.] {
        let samples = (0..48000)
            .map(|n| (std::f32::consts::TAU * frequency * n as f32 / 48000.).sin() * 0.3)
            .collect();
        let mut buffer = PacketBuffer::new(format(48000, 1)).unwrap();
        buffer.push(packet(48000, 0, samples, 1)).unwrap();
        let out = dsp.process(&buffer.finish().unwrap()).unwrap();
        rms.push(
            (out.mono[400..15600]
                .iter()
                .map(|v| f64::from(*v).powi(2))
                .sum::<f64>()
                / 15200.)
                .sqrt(),
        );
    }
    assert!(
        rms[1] / rms[0] < 0.01,
        "12kHz alias attenuation must exceed 40dB: {rms:?}"
    );
}
