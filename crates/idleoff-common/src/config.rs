pub const MAX_IDLE_SECONDS: u32 = 7 * 24 * 60 * 60;
pub const FLAGS_MASK: u32 = 0b1111;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Config {
    pub enabled: bool,
    pub idle_seconds: u32,
    pub warning_enabled: bool,
    pub warning_seconds: u32,
    pub force: bool,
    pub without_login: bool,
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
        }
    }
}

impl Config {
    pub fn valid(self) -> bool {
        (1..=MAX_IDLE_SECONDS).contains(&self.idle_seconds)
            && (1..=MAX_IDLE_SECONDS).contains(&self.warning_seconds)
            && (!self.warning_enabled || self.warning_seconds <= self.idle_seconds)
    }

    pub fn words(self) -> [u32; 3] {
        let flags = u32::from(self.enabled)
            | (u32::from(self.warning_enabled) << 1)
            | (u32::from(self.force) << 2)
            | (u32::from(self.without_login) << 3);
        [self.idle_seconds, self.warning_seconds, flags]
    }

    pub fn from_words([idle_seconds, warning_seconds, flags]: [u32; 3]) -> Option<Self> {
        let config = Self {
            enabled: flags & 1 != 0,
            idle_seconds,
            warning_enabled: flags & 2 != 0,
            warning_seconds,
            force: flags & 4 != 0,
            without_login: flags & 8 != 0,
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
            [0, 1, 0],
            [1, 0, 2],
            [1, 2, 2],
            [1, 1, 16],
            [MAX_IDLE_SECONDS + 1, 1, 0],
        ] {
            assert_eq!(Config::from_words(words), None);
        }
        assert!(Config::from_words([1, 60, 1]).is_some());
    }
}
