/// Extends the session's 32-bit last-input counter across uptime wraps. A
/// backwards or implausibly future change is treated as fresh input.
#[derive(Default)]
pub struct InputClock {
    raw: Option<u32>,
    last: u64,
    observed: u64,
}

impl InputClock {
    pub fn observe(&mut self, now: u64, raw: u32) -> u64 {
        if self.raw == Some(raw) {
            self.observed = now;
            return self.last.min(now);
        }
        let age = u64::from((now as u32).wrapping_sub(raw));
        let candidate = if age <= now && age <= i32::MAX as u64 {
            now - age
        } else {
            now
        };
        // An input tick can trail the sample because of timer granularity.
        self.last = if self.raw.is_some()
            && (candidate <= self.last || candidate.saturating_add(20) < self.observed)
        {
            now
        } else {
            candidate
        };
        self.raw = Some(raw);
        self.observed = now;
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_wrap_and_long_idle() {
        let wrap = 1u64 << 32;
        let mut clock = InputClock::default();
        assert_eq!(clock.observe(wrap - 4, u32::MAX - 6), wrap - 7);
        assert_eq!(clock.observe(wrap + 10, u32::MAX - 6), wrap - 7);
        assert_eq!(clock.observe(wrap * 2 + 10, u32::MAX - 6), wrap - 7);
        assert_eq!(clock.observe(wrap * 2 + 10, 8), wrap * 2 + 8);
        assert_eq!(
            InputClock::default().observe(wrap + 10, u32::MAX - 6),
            wrap - 7
        );
    }

    #[test]
    fn treats_anomalies_as_activity() {
        let mut clock = InputClock::default();
        assert_eq!(clock.observe(10_000, 10_001), 10_000);
        assert_eq!(clock.observe(11_000, 9000), 11_000);
    }
}
