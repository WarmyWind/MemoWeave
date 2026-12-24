#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use memoweave_capture_audio_windows::{native::*, *};
    let _com = ComApartment::enter()?;
    let route = select_process(std::process::id())?;
    let exact = route.clone();
    let gate: CaptureGate = std::sync::Arc::new(move |r| r == &exact);
    let mut stream = NativeAudioStream::open(route, gate)?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut count = 0;
    while std::time::Instant::now() < until {
        match stream.read_packet()? {
            Some(packet) => {
                if count < 8 {
                    println!(
                        "frames={} position={} qpc={:?} flags={}",
                        packet.frames,
                        packet.device_position,
                        packet.qpc_100ns,
                        packet.discontinuity
                    )
                }
                count += 1
            }
            None => stream.wait(10),
        }
    }
    stream.stop()?;
    Ok(())
}
#[cfg(not(windows))]
fn main() {}
