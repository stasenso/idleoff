use idleoff_common::config::Config;
use idleoff_winapi::registry::Key;
use std::io;

pub const ROOT: &str = r"SOFTWARE\IdleOff";
const RUNTIME: &str = r"SOFTWARE\IdleOff\Runtime";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Settings {
    pub config: Config,
    pub autorun: bool,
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
        let Some(bytes) = Key::open(ROOT)?.binary::<20>("Configuration")? else {
            return Ok(Settings {
                autorun: autorun_default,
                ..Settings::default()
            });
        };
        let words: [u32; 5] = std::array::from_fn(|i| {
            u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap())
        });
        let [version, idle, warning, flags, autorun] = words;
        let config = Config::from_words([idle, warning, flags])
            .filter(|_| version == 1 && autorun <= 1)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "invalid IdleOff configuration")
            })?;
        Ok(Settings {
            config,
            autorun: autorun == 1,
        })
    }

    pub fn save(&self, settings: Settings) -> io::Result<()> {
        let [idle, warning, flags] = settings.config.words();
        let mut bytes = [0; 20];
        for (slot, word) in
            bytes
                .chunks_exact_mut(4)
                .zip([1, idle, warning, flags, settings.autorun.into()])
        {
            slot.copy_from_slice(&word.to_le_bytes());
        }
        self.key.set_binary("Configuration", &bytes)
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
