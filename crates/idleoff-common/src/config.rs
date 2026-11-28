pub const MAX_IDLE_SECONDS: u32 = 7 * 24 * 60 * 60;
const FLAGS_MASK: u32 = 0b1111;
const MINUTES_PER_DAY: u32 = 24 * 60;
const MILLIS_PER_MINUTE: u64 = 60_000;
const MILLIS_PER_DAY: u64 = MINUTES_PER_DAY as u64 * MILLIS_PER_MINUTE;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Schedule {
    start: u32,
    end: u32,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            start: 22 * 60,
            end: 7 * 60,
        }
    }
}

impl Schedule {
    pub fn new(start: u32, end: u32) -> Option<Self> {
        (start < MINUTES_PER_DAY && end < MINUTES_PER_DAY && start != end)
            .then_some(Self { start, end })
    }

    pub fn minutes(self) -> [u32; 2] {
        [self.start, self.end]
    }

    /// Returns the start and exclusive end on the same local calendar axis as the input.
    pub fn window_at(self, local_millis: u64) -> Option<(u64, u64)> {
        let start = u64::from(self.start) * MILLIS_PER_MINUTE;
        let end = u64::from(self.end) * MILLIS_PER_MINUTE;
        let duration = (end + MILLIS_PER_DAY - start) % MILLIS_PER_DAY;
        let elapsed = (local_millis % MILLIS_PER_DAY + MILLIS_PER_DAY - start) % MILLIS_PER_DAY;
        if elapsed >= duration {
            return None;
        }
        Some((
            local_millis.checked_sub(elapsed)?,
            local_millis.checked_add(duration - elapsed)?,
        ))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Config {
    pub enabled: bool,
    pub idle_seconds: u32,
    pub warning_enabled: bool,
    pub warning_seconds: u32,
    pub force: bool,
    pub without_login: bool,
    pub schedule: Schedule,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            idle_seconds: 1800,
            warning_enabled: true,
            warning_seconds: 60,
            force: false,
            without_login: true,
            schedule: Schedule::default(),
        }
    }
}

impl Config {
    pub fn valid(self) -> bool {
        (1..=MAX_IDLE_SECONDS).contains(&self.idle_seconds)
            && (1..=MAX_IDLE_SECONDS).contains(&self.warning_seconds)
            && (!self.warning_enabled || self.warning_seconds <= self.idle_seconds)
    }

    pub fn words(self) -> [u32; 5] {
        let flags = u32::from(self.enabled)
            | (u32::from(self.warning_enabled) << 1)
            | (u32::from(self.force) << 2)
            | (u32::from(self.without_login) << 3);
        let [start, end] = self.schedule.minutes();
        [self.idle_seconds, self.warning_seconds, flags, start, end]
    }

    pub fn from_words(
        [idle_seconds, warning_seconds, flags, start, end]: [u32; 5],
    ) -> Option<Self> {
        let config = Self {
            enabled: flags & 1 != 0,
            idle_seconds,
            warning_enabled: flags & 2 != 0,
            warning_seconds,
            force: flags & 4 != 0,
            without_login: flags & 8 != 0,
            schedule: Schedule::new(start, end)?,
        };
        (flags & !FLAGS_MASK == 0 && config.valid()).then_some(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_bounds_and_flags() {
        assert_eq!(
            Config::from_words(Config::default().words()),
            Some(Config::default())
        );
        for words in [
            [0, 1, 0, 0, 1],
            [1, 0, 2, 0, 1],
            [1, 2, 2, 0, 1],
            [1, 1, 16, 0, 1],
            [MAX_IDLE_SECONDS + 1, 1, 0, 0, 1],
            [1, 1, 0, 1, 1],
            [1, 1, 0, 1440, 1],
            [1, 1, 0, 1, u32::MAX],
        ] {
            assert_eq!(Config::from_words(words), None);
        }
        assert!(Config::from_words([1, 60, 1, 0, 1]).is_some());
    }

    #[test]
    fn daily_windows_open_at_start_and_close_at_end() {
        let day = MILLIS_PER_DAY;
        let hour = 60 * MILLIS_PER_MINUTE;
        let overnight = Schedule::default();
        let start = day + 22 * hour;
        let end = 2 * day + 7 * hour;
        assert_eq!(overnight.window_at(start - 1), None);
        for time in [start, 2 * day, end - 1] {
            assert_eq!(overnight.window_at(time), Some((start, end)));
        }
        assert_eq!(overnight.window_at(end), None);
        assert_eq!(
            overnight.window_at(start + day),
            Some((start + day, end + day))
        );

        let daytime = Schedule::new(7 * 60, 22 * 60).unwrap();
        assert_eq!(daytime.window_at(end - 1), None);
        assert_eq!(daytime.window_at(end), Some((end, start + day)));
        assert_eq!(daytime.window_at(start + day), None);
    }
}
