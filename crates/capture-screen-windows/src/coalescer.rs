//! Event debouncing keeps cursor/caret noise out of semantic parsing.
use crate::ScreenError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Content,
    WindowChanged,
    ExplicitRequest,
    CursorOrCaret,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureReason {
    StableChange,
    ExplicitRequest,
    LowFrequencyFallback,
}
#[derive(Debug, Clone, Copy)]
pub struct SamplingConfig {
    pub debounce_ms: u64,
    pub minimum_parse_interval_ms: u64,
    pub fallback_ms: u64,
}
impl Default for SamplingConfig {
    fn default() -> Self {
        Self {
            debounce_ms: 800,
            minimum_parse_interval_ms: 3000,
            fallback_ms: 30000,
        }
    }
}
impl SamplingConfig {
    pub fn validate(&self) -> Result<(), ScreenError> {
        if !(100..=10000).contains(&self.debounce_ms)
            || self.minimum_parse_interval_ms < self.debounce_ms
            || self.minimum_parse_interval_ms > 60000
            || self.fallback_ms < self.minimum_parse_interval_ms
            || self.fallback_ms > 300000
        {
            return Err(ScreenError::Invalid);
        }
        Ok(())
    }
}
#[derive(Default)]
pub struct CaptureCoalescer {
    config: SamplingConfig,
    last_tick: Option<u64>,
    dirty_since: Option<u64>,
    last_change: Option<u64>,
    last_parse: Option<u64>,
    last_fallback: Option<u64>,
    explicit: bool,
    paused: bool,
    static_backoff_level: u8,
}
impl CaptureCoalescer {
    pub fn new(config: SamplingConfig) -> Result<Self, ScreenError> {
        config.validate()?;
        Ok(Self {
            config,
            ..Self::default()
        })
    }
    fn clock(&mut self, now_ms: u64) -> Result<(), ScreenError> {
        if now_ms > memoweave_domain::MAX_WIRE_INTEGER || self.last_tick.is_some_and(|x| now_ms < x)
        {
            return Err(ScreenError::Invalid);
        }
        self.last_tick = Some(now_ms);
        Ok(())
    }
    pub fn trigger(&mut self, now_ms: u64, kind: ChangeKind) -> Result<(), ScreenError> {
        self.clock(now_ms)?;
        if self.paused {
            return Ok(());
        }
        match kind {
            ChangeKind::CursorOrCaret => (),
            ChangeKind::ExplicitRequest => {
                self.explicit = true;
                self.static_backoff_level = 0;
            }
            ChangeKind::Content | ChangeKind::WindowChanged => {
                self.dirty_since.get_or_insert(now_ms);
                self.last_change = Some(now_ms);
                self.static_backoff_level = 0;
            }
        }
        Ok(())
    }
    /// Stretches low-frequency fallback interval exponentially (up to 4x, capped at 300s)
    /// while a foreground window remains perceptually static, saving CPU/battery.
    pub fn note_static_frame(&mut self) {
        self.static_backoff_level = (self.static_backoff_level + 1).min(2);
    }
    /// Resets fallback interval immediately after any meaningful content change.
    pub fn note_changed_frame(&mut self) {
        self.static_backoff_level = 0;
    }
    pub fn effective_fallback_ms(&self) -> u64 {
        let mult = 1u64 << u64::from(self.static_backoff_level);
        self.config.fallback_ms.saturating_mul(mult).min(300_000)
    }
    pub fn due(&mut self, now_ms: u64) -> Result<Option<CaptureReason>, ScreenError> {
        self.clock(now_ms)?;
        if self.paused {
            return Ok(None);
        }
        if self.explicit {
            self.explicit = false;
            self.last_parse = Some(now_ms);
            self.last_fallback = Some(now_ms);
            self.dirty_since = None;
            self.last_change = None;
            return Ok(Some(CaptureReason::ExplicitRequest));
        }
        let interval_ok = self
            .last_parse
            .is_none_or(|x| now_ms - x >= self.config.minimum_parse_interval_ms);
        if interval_ok
            && self
                .last_change
                .is_some_and(|x| now_ms - x >= self.config.debounce_ms)
        {
            self.last_parse = Some(now_ms);
            self.last_fallback = Some(now_ms);
            self.dirty_since = None;
            self.last_change = None;
            return Ok(Some(CaptureReason::StableChange));
        }
        let previous = *self.last_fallback.get_or_insert(now_ms);
        if interval_ok && now_ms - previous >= self.effective_fallback_ms() {
            self.last_parse = Some(now_ms);
            self.last_fallback = Some(now_ms);
            return Ok(Some(CaptureReason::LowFrequencyFallback));
        }
        Ok(None)
    }
    /// Called with a new source-control generation; no old dirty frame survives.
    pub fn pause(&mut self) {
        self.paused = true;
        self.dirty_since = None;
        self.last_change = None;
        self.explicit = false;
        self.static_backoff_level = 0;
    }
    pub fn resume(&mut self, now_ms: u64) -> Result<(), ScreenError> {
        self.clock(now_ms)?;
        self.paused = false;
        self.last_fallback = Some(now_ms);
        self.static_backoff_level = 0;
        Ok(())
    }
}
