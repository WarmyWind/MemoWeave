//! Explicit development probe. Capture arguments select only authorized public-fixture routes.
use memoweave_capture_audio_windows::{native::*, *};
use serde_json::json;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
fn main() {
    if let Err(error) = run() {
        eprintln!("audio_probe_failed={error}");
        std::process::exit(1)
    }
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|v| v == "devices") {
        println!("{}", serde_json::to_string(&endpoints()?)?);
        return Ok(());
    }
    if args.first().is_some_and(|v| v == "schema") {
        println!(
            "{}",
            serde_json::to_string_pretty(&schemars::schema_for!(AudioChunkMetadata))?
        );
        return Ok(());
    }
    if args.first().is_some_and(|v| v == "gate-negative") {
        let route = AudioRoute::SystemMix {
            endpoint_id: "nonexistent-endpoint".into(),
        };
        let result = NativeAudioStream::open(
            route,
            Arc::new(|route| matches!(route, AudioRoute::ProcessTree { .. })),
        );
        assert!(matches!(result, Err(AudioError::Denied)));
        println!("WAC_SCOPE window_only_whole_mix_denied=true device_opened=false");
        return Ok(());
    }
    if args.len() < 3 {
        return Err("usage: devices | schema | gate-negative | process <owned-public-player-pid> <seconds> [tail.raw] | muted-virtual-microphone <endpoint> <seconds>".into());
    }
    let seconds: f64 = args[2].parse()?;
    if !(1.0..=7200.0).contains(&seconds) {
        return Err("invalid duration".into());
    }
    let (route, _muted) = match args[0].as_str() {
        "process" => (select_process(args[1].parse()?)?, None),
        "muted-virtual-microphone" => {
            let selected = endpoints()?
                .into_iter()
                .find(|e| {
                    e.capture && e.id == args[1] && e.name.contains("Steam Streaming Microphone")
                })
                .ok_or(
                    "only the explicit, muted Steam virtual test input is allowed by this probe",
                )?;
            let muted = EndpointMuteGuard::muted(&selected.id)?;
            (
                AudioRoute::Microphone {
                    endpoint_id: selected.id,
                },
                Some(muted),
            )
        }
        _ => return Err("unsupported probe route".into()),
    };
    let selected = route.clone();
    let gate: CaptureGate = Arc::new(move |route| *route == selected);
    let mut stream = NativeAudioStream::open(route, gate)?;
    let format = stream.format().clone();
    println!(
        "{}",
        json!({"kind":"started","format":format,"scope":args[0],"seconds":seconds})
    );
    let started = Instant::now();
    let mut frames = 0u64;
    let mut packets = 0u64;
    let mut clipped = 0u64;
    let mut gaps = 0;
    let mut first_qpc = None;
    let mut last_qpc = None;
    let mut position = None;
    let mut sum = 0f64;
    let mut max = 0f32;
    let max_tail = format.sample_rate as usize * format.channels as usize * 30;
    let mut tail = std::collections::VecDeque::with_capacity(max_tail);
    while started.elapsed() < Duration::from_secs_f64(seconds) {
        stream.wait(20);
        while let Some(packet) = stream.read_packet()? {
            if packet.discontinuity {
                gaps += 1
            }
            if first_qpc.is_none() {
                first_qpc = packet.qpc_100ns
            }
            last_qpc = packet.qpc_100ns;
            if let Some(previous) = position {
                assert!(packet.device_position >= previous)
            }
            position = Some(packet.device_position);
            frames += u64::from(packet.frames);
            packets += 1;
            clipped += packet.clipped_samples;
            for sample in packet.samples.iter() {
                sum += f64::from(*sample).powi(2);
                max = max.max(sample.abs());
                if args.get(3).is_some() {
                    if tail.len() == max_tail {
                        tail.pop_front();
                    }
                    tail.push_back(*sample);
                }
            }
        }
    }
    stream.stop()?;
    let elapsed = started.elapsed().as_secs_f64();
    if args[0] == "muted-virtual-microphone" && max > 0.0001 {
        return Err(
            "muted virtual endpoint produced non-silent samples; no raw recording saved".into(),
        );
    }
    if let Some(file) = args.get(3) {
        if args[0] != "process" {
            return Err("raw output is allowed only for the explicitly owned public player".into());
        }
        let raw = tail
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>();
        std::fs::write(file, raw)?
    }
    println!(
        "{}",
        json!({"kind":"complete","scope":args[0],"actual_wasapi":true,"wall_seconds":elapsed,"sample_rate":format.sample_rate,"channels":format.channels,"frames":frames,"audio_seconds":frames as f64/format.sample_rate as f64,"packets":packets,"discontinuity_packets":gaps,"clipped_samples":clipped,"max_abs":max,"rms":(sum/(frames as f64*format.channels as f64).max(1.0)).sqrt(),"first_qpc_100ns":first_qpc,"last_qpc_100ns":last_qpc,"tail_samples":tail.len(),"ambient_audio_persisted":false})
    );
    Ok(())
}
