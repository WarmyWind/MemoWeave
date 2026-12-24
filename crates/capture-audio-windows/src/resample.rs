//! Runs on the bounded sink worker, never in the WASAPI input pump.
use crate::{buffer::RawAudioBlock, *};
use rubato::{
    Async, FixedAsync, Resampler, SincInterpolationParameters,
    audioadapter_buffers::direct::SequentialSlice,
};
use zeroize::Zeroizing;

pub const MODEL_SAMPLE_RATE: u32 = 16000;
pub const RESAMPLER_ID: &str =
    "rubato-5.0.1-sinc256-cubic-blackmanharris2-auto-cutoff-mono-mean-delay-trimmed-v1";
pub struct ModelAudio {
    pub mono: Zeroizing<Vec<f32>>,
    pub global_start_sample: u64,
    pub original_first_frame: u64,
    pub original_end_frame: u64,
}
pub struct BlockResampler {
    rate: u32,
    resampler: Option<Async<f32>>,
}
impl BlockResampler {
    pub fn new(rate: u32) -> Result<Self, AudioError> {
        if !(8000..=192000).contains(&rate) {
            return Err(AudioError::UnsupportedFormat);
        }
        let resampler = if rate == MODEL_SAMPLE_RATE {
            None
        } else {
            Some(
                Async::<f32>::new_sinc(
                    f64::from(MODEL_SAMPLE_RATE) / f64::from(rate),
                    1.0,
                    &SincInterpolationParameters::default(),
                    1024,
                    1,
                    FixedAsync::Input,
                )
                .map_err(|_| AudioError::UnsupportedFormat)?,
            )
        };
        Ok(Self { rate, resampler })
    }
    pub fn process(&mut self, block: &RawAudioBlock) -> Result<ModelAudio, AudioError> {
        if block.format.sample_rate != self.rate
            || block.format.channels == 0
            || block.end_frame < block.first_frame
            || block.frames() != block.end_frame - block.first_frame
        {
            return Err(AudioError::Invalid);
        }
        let start = block
            .first_frame
            .checked_mul(u64::from(MODEL_SAMPLE_RATE))
            .ok_or(AudioError::Invalid)?
            / u64::from(self.rate);
        let end = block
            .end_frame
            .checked_mul(u64::from(MODEL_SAMPLE_RATE))
            .ok_or(AudioError::Invalid)?
            / u64::from(self.rate);
        let expected = (end - start) as usize;
        let channels = block.format.channels as usize;
        let mono = Zeroizing::new(
            block
                .samples
                .chunks_exact(channels)
                .map(|frame| {
                    frame.iter().map(|s| f64::from(*s)).sum::<f64>() as f32 / channels as f32
                })
                .collect::<Vec<_>>(),
        );
        let mut output = if let Some(resampler) = &mut self.resampler {
            let input = SequentialSlice::new(mono.as_slice(), 1, mono.len())
                .map_err(|_| AudioError::Invalid)?;
            // process_all resets only DSP history, trims its startup delay and emits the complete tail.
            Zeroizing::new(
                resampler
                    .process_all(&input, mono.len(), None)
                    .map_err(|_| AudioError::Invalid)?
                    .take_data(),
            )
        } else {
            mono
        };
        // Half-open absolute frame ownership prevents a duplicated sample at fractional block boundaries.
        if output.len() < expected || output.len() > expected + 1 {
            return Err(AudioError::Invalid);
        }
        output.truncate(expected);
        if output.iter().any(|sample| !sample.is_finite()) {
            return Err(AudioError::Invalid);
        }
        Ok(ModelAudio {
            mono: output,
            global_start_sample: start,
            original_first_frame: block.first_frame,
            original_end_frame: block.end_frame,
        })
    }
}
/// Original-rate/channel IEEE-float WAV. PCM16/24 conversion is exact; PCM32 is quantized to f32.
/// Original device bit depth stays in metadata; this is not a bit-exact PCM32 archival format.
pub fn native_wav(block: &RawAudioBlock) -> Result<Zeroizing<Vec<u8>>, AudioError> {
    let channels = block.format.channels;
    let rate = block.format.sample_rate;
    let data_bytes = block
        .samples
        .len()
        .checked_mul(4)
        .ok_or(AudioError::Invalid)?;
    let total = 56usize.checked_add(data_bytes).ok_or(AudioError::Invalid)?;
    if total > 128 * 1024 * 1024 || block.frames() > u64::from(u32::MAX) {
        return Err(AudioError::Invalid);
    }
    let mut out = Zeroizing::new(Vec::with_capacity(total));
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((total - 8) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&3u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * u32::from(channels) * 4).to_le_bytes());
    out.extend_from_slice(&(channels * 4).to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(b"fact");
    out.extend_from_slice(&4u32.to_le_bytes());
    out.extend_from_slice(&(block.frames() as u32).to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_bytes as u32).to_le_bytes());
    for value in block.samples.iter() {
        out.extend_from_slice(&value.to_le_bytes())
    }
    // RIFF header + fmt16 + fact4 + data header = 56 bytes.
    let riff = (out.len() - 8) as u32;
    out[4..8].copy_from_slice(&riff.to_le_bytes());
    Ok(out)
}
