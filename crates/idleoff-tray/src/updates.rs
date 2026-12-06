use idleoff_common::protocol::SERVICE;
use idleoff_winapi::{gui::Window, http, msi, registry::Key, service};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    env, fmt, fs, io,
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const TITLE: &str = "Обновление IdleOff";
const REGISTRY_KEY: &str = r"SOFTWARE\IdleOff\Updates";
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const USER_AGENT: &str = concat!("IdleOff/", env!("CARGO_PKG_VERSION"));
const MAX_MSI: usize = 32 * 1024 * 1024;
// Matches the upgrade family in installer/Package.wxs.
const UPGRADE_CODE: &str = "{0473168C-7E2D-45D2-9C82-A8FF0E41C33A}";

pub struct Updates {
    available: bool,
    automatic: bool,
    last_offered: u32,
    next_check: Instant,
    running: Option<Receiver<Completion>>,
}

enum Completion {
    Checked {
        manual: bool,
        result: io::Result<Option<Update>>,
    },
    Downloaded(io::Result<Installer>),
}

impl Updates {
    pub fn new() -> Self {
        let available = service::state(SERVICE).is_ok();
        let key = available
            .then(|| Key::open_user(REGISTRY_KEY).ok())
            .flatten();
        let automatic = key
            .as_ref()
            .and_then(|key| key.binary("Automatic").ok().flatten())
            == Some([1]);
        let last_offered = key
            .as_ref()
            .and_then(|key| key.binary("LastOffered").ok().flatten())
            .map_or(0, u32::from_le_bytes);
        Self {
            available,
            automatic,
            last_offered,
            next_check: Instant::now(),
            running: None,
        }
    }

    pub fn available(&self) -> bool {
        self.available
    }

    pub fn automatic(&self) -> bool {
        self.automatic
    }

    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    pub fn toggle(&mut self, window: Window) {
        let enabled = !self.automatic;
        match Key::create_user(REGISTRY_KEY)
            .and_then(|key| key.set_binary("Automatic", &[enabled.into()]))
        {
            Ok(()) => {
                self.automatic = enabled;
                self.next_check = Instant::now();
            }
            Err(error) => window.message(
                TITLE,
                &format!("Не удалось сохранить настройку.\n{error}"),
                true,
            ),
        }
    }

    pub fn check(&mut self, window: Window, manual: bool) {
        if !self.available || self.busy() {
            return;
        }
        self.next_check = Instant::now() + CHECK_INTERVAL;
        self.start(window, manual, move || Completion::Checked {
            manual,
            result: find_update(),
        });
    }

    pub fn tick(&mut self, window: Window) {
        if let Some(task) = &self.running {
            match task.try_recv() {
                Ok(completion) => {
                    self.running = None;
                    self.complete(window, completion);
                }
                Err(TryRecvError::Disconnected) => self.running = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.automatic && Instant::now() >= self.next_check {
            self.check(window, false);
        }
    }

    fn start(
        &mut self,
        window: Window,
        report_failure: bool,
        task: impl FnOnce() -> Completion + Send + 'static,
    ) {
        let (send, receive) = mpsc::channel();
        match thread::Builder::new()
            .name("IdleOff update".into())
            .spawn(move || {
                let _ = send.send(task());
            }) {
            Ok(_) => self.running = Some(receive),
            Err(error) if report_failure => window.message(TITLE, &error.to_string(), true),
            Err(_) => {}
        }
    }

    fn complete(&mut self, window: Window, completion: Completion) {
        match completion {
            Completion::Checked {
                manual,
                result: Ok(Some(update)),
            } if manual || (self.automatic && update.version.0 > self.last_offered) => {
                self.offer(window, update);
            }
            Completion::Checked {
                manual: true,
                result: Ok(None),
            } => {
                window.message(TITLE, "Установлена последняя версия IdleOff.", false);
            }
            Completion::Checked {
                manual: true,
                result: Err(error),
            } => {
                window.message(
                    TITLE,
                    &format!("Не удалось проверить обновления.\n{error}"),
                    true,
                );
            }
            Completion::Checked { .. } => {}
            Completion::Downloaded(result) => {
                if let Err(error) = result.and_then(|installer| installer.start(window)) {
                    if error.raw_os_error() != Some(1223) {
                        window.message(
                            TITLE,
                            &format!("Не удалось установить обновление.\n{error}"),
                            true,
                        );
                    }
                }
            }
        }
    }

    fn offer(&mut self, window: Window, update: Update) {
        self.last_offered = self.last_offered.max(update.version.0);
        let _ = Key::create_user(REGISTRY_KEY)
            .and_then(|key| key.set_binary("LastOffered", &self.last_offered.to_le_bytes()));
        let message = format!(
            "Доступна версия IdleOff {} на {}.\nУстановленная версия {}.\n\nСкачать и запустить установщик? Windows запросит разрешение на установку.",
            update.version, update.source.name(), env!("CARGO_PKG_VERSION")
        );
        if window.confirm(TITLE, &message) {
            self.start(window, true, move || {
                Completion::Downloaded(update.download())
            });
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Version(u32);

impl Version {
    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let major = u32::from(parts.next()?.parse::<u8>().ok()?);
        let minor = u32::from(parts.next()?.parse::<u8>().ok()?);
        let build = u32::from(parts.next()?.parse::<u16>().ok()?);
        let version = Self(major << 24 | minor << 16 | build);
        (parts.next().is_none() && version.to_string() == text).then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            out,
            "{}.{}.{}",
            self.0 >> 24,
            (self.0 >> 16) & 0xff,
            self.0 & 0xffff
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Gitea,
    GitHub,
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Gitea => "Gitea",
            Self::GitHub => "GitHub",
        }
    }

    fn latest(self, current: Version) -> io::Result<Option<Update>> {
        let (host, path) = match self {
            Self::Gitea => (
                "git.enso.pro",
                "/api/v1/repos/StasEnso/idleoff/releases/latest",
            ),
            Self::GitHub => ("api.github.com", "/repos/stasenso/idleoff/releases/latest"),
        };
        let Some(body) = http::get(host, path, USER_AGENT, 1024 * 1024)? else {
            return Ok(None);
        };
        let release: Release = serde_json::from_slice(&body)?;
        Ok(release.update(self, current))
    }

    fn asset(self, version: Version, filename: &str, size: usize) -> io::Result<Vec<u8>> {
        let (host, repo) = match self {
            Self::Gitea => ("git.enso.pro", "StasEnso/idleoff"),
            Self::GitHub => ("github.com", "stasenso/idleoff"),
        };
        let path = format!("/{repo}/releases/download/v{version}/{filename}");
        http::get(host, &path, USER_AGENT, size)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "MSI отсутствует в релизе"))
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: usize,
    digest: Option<String>,
}

impl Release {
    fn update(self, source: Source, current: Version) -> Option<Update> {
        let version = Version::parse(self.tag_name.strip_prefix('v')?)?;
        if self.draft || self.prerelease || version <= current {
            return None;
        }
        let filename = format!("IdleOff-{version}-x64.msi");
        let asset = self
            .assets
            .into_iter()
            .find(|asset| asset.name == filename && (1..=MAX_MSI).contains(&asset.size))?;
        Some(Update {
            source,
            version,
            asset,
        })
    }
}

struct Update {
    source: Source,
    version: Version,
    asset: Asset,
}

fn find_update() -> io::Result<Option<Update>> {
    let current = Version::parse(env!("CARGO_PKG_VERSION")).expect("valid workspace version");
    let mut candidates = Vec::new();
    let mut error = None;
    for source in [Source::Gitea, Source::GitHub] {
        match source.latest(current) {
            Ok(Some(update)) => candidates.push(update),
            Ok(None) => {}
            Err(cause) => error = Some(io::Error::other(format!("{}: {cause}", source.name()))),
        }
    }
    let update = candidates
        .into_iter()
        .max_by_key(|update| (update.version, update.source == Source::Gitea));
    match (update, error) {
        (None, Some(error)) => Err(error),
        (update, _) => Ok(update),
    }
}

impl Update {
    fn download(self) -> io::Result<Installer> {
        let data = self
            .source
            .asset(self.version, &self.asset.name, self.asset.size)?;
        if data.len() != self.asset.size {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Размер MSI не совпадает с опубликованным",
            ));
        }
        if let Some(digest) = &self.asset.digest {
            let actual = format!("sha256:{:x}", Sha256::digest(&data));
            if !actual.eq_ignore_ascii_case(digest) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Контрольная сумма MSI не совпадает",
                ));
            }
        }
        let base = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "Каталог локальных данных Windows недоступен",
                )
            })?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let root = base.join("IdleOff").join("Updates");
        fs::create_dir_all(&root)?;
        let directory = root.join(format!(
            "{}-{}-{stamp}",
            self.source.name(),
            std::process::id()
        ));
        fs::create_dir(&directory)?;
        let installer = Installer {
            path: directory.join(&self.asset.name),
            keep: false,
        };
        fs::write(&installer.path, data)?;
        msi::verify_package(
            &installer.path,
            "IdleOff",
            &self.version.to_string(),
            UPGRADE_CODE,
        )?;
        Ok(installer)
    }
}

struct Installer {
    path: PathBuf,
    keep: bool,
}

impl Installer {
    fn start(mut self, window: Window) -> io::Result<()> {
        window.install_msi(&self.path)?;
        self.keep = true;
        Ok(())
    }
}

impl Drop for Installer {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_file(&self.path);
            if let Some(directory) = self.path.parent() {
                let _ = fs::remove_dir(directory);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, draft: bool, prerelease: bool, asset: &str, size: usize) -> Release {
        serde_json::from_value(serde_json::json!({
            "tag_name": tag,
            "draft": draft,
            "prerelease": prerelease,
            "assets": [{ "name": asset, "size": size }],
        }))
        .unwrap()
    }

    #[test]
    fn compares_three_numeric_msi_version_fields() {
        assert!(Version::parse("0.10.0") > Version::parse("0.9.123"));
        assert!(Version::parse("255.255.65535").is_some());
        for invalid in [
            "1.2",
            "1.2.3.4",
            "1.2.03",
            "1.2.3-rc.1",
            "1.2.65536",
            "256.0.0",
        ] {
            assert!(Version::parse(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn offers_only_a_new_stable_release_with_the_expected_msi() {
        let current = Version::parse("0.2.1").unwrap();
        let msi = "IdleOff-0.3.0-x64.msi";
        let update = release("v0.3.0", false, false, msi, 100)
            .update(Source::Gitea, current)
            .unwrap();
        assert_eq!(update.version.to_string(), "0.3.0");
        assert_eq!(update.asset.name, msi);
        for ignored in [
            release("v0.3.0", true, false, msi, 100),
            release("v0.3.0", false, true, msi, 100),
            release("v0.2.1", false, false, "IdleOff-0.2.1-x64.msi", 100),
            release("v0.2.0", false, false, "IdleOff-0.2.0-x64.msi", 100),
            release("v0.3.0", false, false, "IdleOff-0.3.0-arm64.msi", 100),
            release("v0.3.0", false, false, msi, MAX_MSI + 1),
        ] {
            assert!(ignored.update(Source::GitHub, current).is_none());
        }
    }
}
