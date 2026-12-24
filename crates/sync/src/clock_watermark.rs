//! Clock corrections are separate interpretations; the phone's original marks remain immutable.
use memoweave_domain::{BootId, DeviceId, MAX_WIRE_INTEGER, MonotonicStamp, TimeMark, Validate};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClockEstimate {
    pub device_id: DeviceId,
    pub boot_id: BootId,
    /// Add this value to a phone UTC mark to estimate primary UTC.
    pub primary_minus_phone_ms: i64,
    pub uncertainty_ms: u64,
    pub measured_phone_elapsed_ms: u64,
    pub measured_phone_utc_ms: i64,
}
impl ClockEstimate {
    /// Primary initiates the exchange, so it can validate its own monotonic duration.
    pub fn from_primary_exchange(
        sent: &TimeMark,
        phone_received: &TimeMark,
        phone_sent: &TimeMark,
        received: &TimeMark,
        phone_position: &MonotonicStamp,
        primary_elapsed_ms: u64,
    ) -> Option<Self> {
        for mark in [sent, phone_received, phone_sent, received] {
            mark.validate().ok()?;
        }
        let t1 = sent.utc.timestamp_millis() as i128;
        let t2 = phone_received.utc.timestamp_millis() as i128;
        let t3 = phone_sent.utc.timestamp_millis() as i128;
        let t4 = received.utc.timestamp_millis() as i128;
        if t3 < t2
            || t4 < t1
            || (t4 - t1 - primary_elapsed_ms as i128).abs() > 100
            || primary_elapsed_ms > 60000
            || phone_position.elapsed_ms > MAX_WIRE_INTEGER
        {
            return None;
        }
        let network = (t4 - t1) - (t3 - t2);
        if network < 0 {
            return None;
        }
        let uncertainty = (network + 1) / 2
            + [sent, phone_received, phone_sent, received]
                .iter()
                .map(|m| m.uncertainty_ms as i128)
                .sum::<i128>();
        Some(Self {
            device_id: phone_position.device_id,
            boot_id: phone_position.boot_id,
            primary_minus_phone_ms: ((t1 - t2 + t4 - t3) / 2).try_into().ok()?,
            uncertainty_ms: uncertainty.try_into().ok()?,
            measured_phone_elapsed_ms: phone_position.elapsed_ms,
            measured_phone_utc_ms: phone_sent.utc.timestamp_millis(),
        })
    }
    /// NTP-style four wall marks plus a matching phone monotonic elapsed interval.
    /// Disagreement with monotonic time rejects wall-clock jumps during the exchange.
    pub fn from_exchange(
        sent: &TimeMark,
        primary_received: &TimeMark,
        primary_sent: &TimeMark,
        received: &TimeMark,
        phone_sent: &MonotonicStamp,
        phone_received: &MonotonicStamp,
    ) -> Option<Self> {
        for mark in [sent, primary_received, primary_sent, received] {
            mark.validate().ok()?;
        }
        if phone_sent.device_id != phone_received.device_id
            || phone_sent.boot_id != phone_received.boot_id
            || phone_received.elapsed_ms > MAX_WIRE_INTEGER
        {
            return None;
        }
        let monotonic = phone_received
            .elapsed_ms
            .checked_sub(phone_sent.elapsed_ms)?;
        let t1 = sent.utc.timestamp_millis() as i128;
        let t2 = primary_received.utc.timestamp_millis() as i128;
        let t3 = primary_sent.utc.timestamp_millis() as i128;
        let t4 = received.utc.timestamp_millis() as i128;
        if t4 < t1 || t3 < t2 || (t4 - t1 - monotonic as i128).abs() > 100 {
            return None;
        }
        let round_trip = (t4 - t1).checked_sub(t3 - t2)?;
        if !(0..=60_000).contains(&round_trip) {
            return None;
        }
        let uncertainty = (round_trip + 1) / 2
            + [sent, primary_received, primary_sent, received]
                .iter()
                .map(|m| m.uncertainty_ms as i128)
                .sum::<i128>();
        Some(Self {
            device_id: phone_sent.device_id,
            boot_id: phone_sent.boot_id,
            primary_minus_phone_ms: ((t2 - t1 + t3 - t4) / 2).try_into().ok()?,
            uncertainty_ms: uncertainty.try_into().ok()?,
            measured_phone_elapsed_ms: phone_received.elapsed_ms,
            measured_phone_utc_ms: received.utc.timestamp_millis(),
        })
    }
    /// Bounded extrapolation (24h, conservative 100ppm drift); never apply across boots.
    pub fn correct(&self, original: &TimeMark, position: &MonotonicStamp) -> Option<TimeMark> {
        original.validate().ok()?;
        let age = position.elapsed_ms.abs_diff(self.measured_phone_elapsed_ms);
        let expected = self.measured_phone_utc_ms as i128 + position.elapsed_ms as i128
            - self.measured_phone_elapsed_ms as i128;
        if position.device_id != self.device_id
            || position.boot_id != self.boot_id
            || position.elapsed_ms > MAX_WIRE_INTEGER
            || age > 86_400_000
            || (original.utc.timestamp_millis() as i128 - expected).abs()
                > 1000 + age.div_ceil(10_000) as i128 + original.uncertainty_ms as i128
        {
            return None;
        }
        let mut corrected = original.clone();
        corrected.utc = original
            .utc
            .checked_add_signed(chrono::Duration::try_milliseconds(
                self.primary_minus_phone_ms,
            )?)?;
        corrected.uncertainty_ms = original
            .uncertainty_ms
            .checked_add(self.uncertainty_ms)?
            .checked_add(age.div_ceil(10_000))?;
        corrected.validate().ok()?;
        Some(corrected)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SequenceGap {
    pub first: u64,
    pub last: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamWatermark {
    pub contiguous: u64,
    pub highest_seen: u64,
    pub gaps: Vec<SequenceGap>,
}
impl StreamWatermark {
    /// O(n log n) in actual rows; a malicious huge sequence does not allocate its gaps.
    pub fn from_sequences(mut sequences: Vec<u64>) -> Option<Self> {
        if sequences.iter().any(|n| *n == 0 || *n > MAX_WIRE_INTEGER) {
            return None;
        }
        sequences.sort_unstable();
        sequences.dedup();
        let mut next = 1;
        let mut contiguous = 0;
        let mut gaps = Vec::new();
        for sequence in &sequences {
            if *sequence > next {
                gaps.push(SequenceGap {
                    first: next,
                    last: sequence - 1,
                });
            }
            if gaps.is_empty() {
                contiguous = *sequence;
            }
            next = sequence + 1;
        }
        Some(Self {
            contiguous,
            highest_seen: sequences.last().copied().unwrap_or(0),
            gaps,
        })
    }
}
