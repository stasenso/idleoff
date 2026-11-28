use idleoff_common::config::{Config, Schedule};
use idleoff_winapi::registry::Key;
use std::io;

pub const ROOT: &str = r"SOFTWARE\IdleOff";
const RUNTIME: &str = r"SOFTWARE\IdleOff\Runtime";
const CONFIG_BYTES: usize = 28;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub config: Config,
    pub autorun: bool,
}

impl Settings {
    fn decode(bytes: &[u8]) -> Option<Self> {
        let [idle, warning, flags, autorun, start, end] = match bytes.len() {
            20 => {
                let [1, idle, warning, flags, autorun] = decode_words(bytes) else {
                    return None;
                };
                let [start, end] = Schedule::default().minutes();
                [idle, warning, flags, autorun, start, end]
            }
            CONFIG_BYTES => {
                let [2, idle, warning, flags, autorun, start, end] = decode_words(bytes) else {
                    return None;
                };
                [idle, warning, flags, autorun, start, end]
            }
            _ => return None,
        };
        if autorun > 1 {
            return None;
        }
        Some(Self {
            config: Config::from_words([idle, warning, flags, start, end])?,
            autorun: autorun == 1,
        })
    }

    fn encode(self) -> [u8; CONFIG_BYTES] {
        let [idle, warning, flags, start, end] = self.config.words();
        let mut bytes = [0; CONFIG_BYTES];
        for (slot, word) in bytes.chunks_exact_mut(4).zip([
            2,
            idle,
            warning,
            flags,
            self.autorun.into(),
            start,
            end,
        ]) {
            slot.copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }
}

fn decode_words<const N: usize>(bytes: &[u8]) -> [u32; N] {
    std::array::from_fn(|i| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()))
}

pub struct Store {
    key: Key,
    runtime: Key,
}

impl Store {
    pub fn open() -> io::Result<Self> {
        Ok(Self {
            key: Key::create(ROOT, false)?,
            runtime: Key::create(RUNTIME, true)?,
        })
    }

    pub fn load(&self, autorun_default: bool) -> io::Result<Settings> {
        let mut bytes = [0; CONFIG_BYTES];
        let Some(size) = self.key.read_binary("Configuration", &mut bytes)? else {
            return Ok(Settings {
                autorun: autorun_default,
                ..Settings::default()
            });
        };
        Settings::decode(&bytes[..size]).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "invalid IdleOff configuration")
        })
    }

    pub fn save(&self, settings: Settings) -> io::Result<()> {
        self.key.set_binary("Configuration", &settings.encode())
    }

    pub fn runtime(&self, name: &str) -> io::Result<u64> {
        Ok(self
            .runtime
            .binary(name)?
            .map(u64::from_le_bytes)
            .unwrap_or_default())
    }

    pub fn set_runtime(&self, name: &str, value: u64) -> io::Result<()> {
        self.runtime.set_binary(name, &value.to_le_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_legacy_preferences_and_round_trips_the_schedule() {
        let legacy = [1u32, 900, 15, 0b0110, 1].map(u32::to_le_bytes).concat();
        let expected = Config {
            enabled: false,
            idle_seconds: 900,
            warning_enabled: true,
            warning_seconds: 15,
            force: true,
            without_login: false,
            schedule: Schedule::default(),
        };
        let mut settings = Settings::decode(&legacy).unwrap();
        assert_eq!(settings.config, expected);
        assert!(settings.autorun);
        settings.config.schedule = Schedule::new(60, 1380).unwrap();
        let mut encoded = settings.encode();
        assert_eq!(Settings::decode(&encoded), Some(settings));
        assert!(Settings::decode(&encoded[..20]).is_none());
        encoded[24..28].copy_from_slice(&1440u32.to_le_bytes());
        assert!(Settings::decode(&encoded).is_none());
    }
}
