//! VAD-conditioned signal/noise estimate. Overlap is never guessed from volume.
use crate::{IdentityError, VoiceQuality};
use memoweave_model_gateway::SpeechSpan;

pub fn assess_quality(
    pcm: &[f32],
    speech: &[SpeechSpan],
    single_speaker_confirmed: bool,
) -> Result<VoiceQuality, IdentityError> {
    if pcm.is_empty()
        || pcm.len() > 480000
        || pcm.iter().any(|x| !x.is_finite() || x.abs() > 2.0)
        || speech.len() > 1000
    {
        return Err(IdentityError::Invalid);
    }
    let mut mask = vec![false; pcm.len()];
    let mut last = 0;
    for span in speech {
        if span.start_sample >= span.end_sample
            || span.end_sample > pcm.len() as u64
            || span.start_sample < last
        {
            return Err(IdentityError::Invalid);
        }
        mask[span.start_sample as usize..span.end_sample as usize].fill(true);
        last = span.end_sample;
    }
    let mut signal = 0.;
    let mut noise = 0.;
    let mut voiced = 0;
    let mut clipped = 0;
    for (sample, talking) in pcm.iter().zip(&mask) {
        if sample.abs() >= 0.999 {
            clipped += 1;
        }
        if *talking {
            signal += f64::from(*sample).powi(2);
            voiced += 1;
        } else {
            noise += f64::from(*sample).powi(2);
        }
    }
    let silent = pcm.len() - voiced;
    let snr = if voiced > 0 && silent >= 8000 {
        let voice_power = signal / voiced as f64;
        let noise_power = (noise / silent as f64).max(1e-12);
        (voice_power > 0.)
            .then(|| (10. * (voice_power / noise_power).log10()).clamp(-120., 120.) as f32)
    } else {
        None
    };
    Ok(VoiceQuality {
        voiced_ms: voiced as u64 * 1000 / 16000,
        snr_db: snr,
        overlap: single_speaker_confirmed.then_some(false),
        clipped_fraction: clipped as f32 / pcm.len() as f32,
    })
}
