//! Sample-exact boundaries. Only owned ranges create utterances; padding is context.
use crate::SpeechError;
use memoweave_domain::MAX_WIRE_INTEGER;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const SAMPLE_RATE: u32 = 16000;
pub const FRAME_SAMPLES: usize = 512;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct VadFrame {
    pub start_sample: u64,
    pub valid_samples: u32,
    pub probability: f32,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SegmentQuality {
    Normal,
    TooShort,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AudioSegment {
    pub core_start: u64,
    pub core_end: u64,
    pub input_start: u64,
    pub input_end: u64,
    pub forced_split: bool,
    pub quality: SegmentQuality,
}
pub struct PcmFrame {
    pub start_sample: u64,
    pub valid_samples: u32,
    pub samples: [f32; FRAME_SAMPLES],
}
#[derive(Default)]
pub struct FrameAssembler {
    pending: Vec<f32>,
    emitted: u64,
    finished: bool,
}
impl FrameAssembler {
    pub fn push(&mut self, pcm: &[f32]) -> Result<Vec<PcmFrame>, SpeechError> {
        if self.finished
            || pcm.len() > SAMPLE_RATE as usize * 60
            || pcm.iter().any(|x| !x.is_finite() || x.abs() > 2.0)
            || self.emitted + self.pending.len() as u64 + pcm.len() as u64 > MAX_WIRE_INTEGER
        {
            return Err(SpeechError::Invalid);
        }
        self.pending.extend_from_slice(pcm);
        let mut frames = vec![];
        let complete = self.pending.len() / FRAME_SAMPLES;
        for row in self.pending[..complete * FRAME_SAMPLES]
            .as_chunks::<FRAME_SAMPLES>()
            .0
        {
            let samples = *row;
            frames.push(PcmFrame {
                start_sample: self.emitted,
                valid_samples: FRAME_SAMPLES as u32,
                samples,
            });
            self.emitted += FRAME_SAMPLES as u64;
        }
        self.pending.drain(..complete * FRAME_SAMPLES);
        Ok(frames)
    }
    pub fn finish(&mut self) -> Result<Option<PcmFrame>, SpeechError> {
        if self.finished {
            return Err(SpeechError::Invalid);
        }
        self.finished = true;
        if self.pending.is_empty() {
            return Ok(None);
        }
        let mut samples = [0.0; FRAME_SAMPLES];
        samples[..self.pending.len()].copy_from_slice(&self.pending);
        let result = PcmFrame {
            start_sample: self.emitted,
            valid_samples: self.pending.len() as u32,
            samples,
        };
        self.pending.clear();
        Ok(Some(result))
    }
}
#[derive(Default)]
pub struct Segmenter {
    next: u64,
    start: Option<u64>,
    last_voice: u64,
    voiced: u64,
    pending: VecDeque<AudioSegment>,
    finished: bool,
    short_frame: bool,
    continuation: bool,
}
impl Segmenter {
    const PAD: u64 = 2560;
    const NATURAL_SILENCE: u64 = 10240;
    const TARGET: u64 = 240000;
    const SHORT_PAUSE: u64 = 2560;
    const MAX_CORE: u64 = 474624; // whole frames; + two pads <= 30 seconds
    fn close(&mut self, end: u64, forced: bool) {
        let start = self.start.take().expect("active segment");
        self.pending.push_back(AudioSegment {
            core_start: start,
            core_end: end,
            input_start: start.saturating_sub(Self::PAD),
            input_end: end + Self::PAD,
            forced_split: forced,
            quality: if self.voiced < 4000 {
                SegmentQuality::TooShort
            } else {
                SegmentQuality::Normal
            },
        });
        self.voiced = 0;
    }
    fn ready(&mut self, flush: bool) -> Vec<AudioSegment> {
        let mut output = vec![];
        while self
            .pending
            .front()
            .is_some_and(|x| flush || x.input_end <= self.next)
        {
            let mut segment = self.pending.pop_front().unwrap();
            if flush {
                segment.input_end = segment.input_end.min(self.next)
            }
            output.push(segment);
        }
        output
    }
    pub fn push(&mut self, frame: VadFrame) -> Result<Vec<AudioSegment>, SpeechError> {
        if self.finished
            || self.short_frame
            || frame.start_sample != self.next
            || frame.valid_samples == 0
            || frame.valid_samples > FRAME_SAMPLES as u32
            || !frame.probability.is_finite()
            || !(0.0..=1.0).contains(&frame.probability)
            || self.next > MAX_WIRE_INTEGER - FRAME_SAMPLES as u64 - Self::PAD
        {
            return Err(SpeechError::Invalid);
        }
        self.short_frame = frame.valid_samples < FRAME_SAMPLES as u32;
        self.next += u64::from(frame.valid_samples);
        let voice = frame.probability
            >= if self.start.is_some() || self.continuation {
                0.35
            } else {
                0.5
            };
        self.continuation = false;
        if voice {
            self.start.get_or_insert(frame.start_sample);
            self.last_voice = self.next;
            self.voiced += u64::from(frame.valid_samples);
        }
        if let Some(start) = self.start {
            let silence = self.next - self.last_voice;
            if silence >= Self::NATURAL_SILENCE
                || (self.last_voice - start >= Self::TARGET && silence >= Self::SHORT_PAUSE)
            {
                self.close(self.last_voice, false);
            } else if self.next - start >= Self::MAX_CORE {
                self.close(self.next, true);
                self.continuation = voice;
            }
        }
        Ok(self.ready(false))
    }
    pub fn finish(&mut self) -> Result<Vec<AudioSegment>, SpeechError> {
        if self.finished {
            return Err(SpeechError::Invalid);
        }
        self.finished = true;
        if self.start.is_some() {
            self.close(self.last_voice, false)
        }
        Ok(self.ready(true))
    }
}
