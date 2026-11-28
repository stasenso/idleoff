#![windows_subsystem = "windows"]

use idleoff_common::{
    config::{Config, MAX_IDLE_SECONDS},
    protocol::{Failure, Mode, Pause, Reply, Request, Status, LEGACY_SERVICE, PIPE, SERVICE},
};
use idleoff_winapi::{
    gui::{self, App, Control, ControlType, Event, Font, IconColor, Menu, TrayIcon, Window},
    pipe, service,
};
use std::io;

const TOGGLE: u16 = 10;
const PAUSE_30: u16 = 11;
const PAUSE_60: u16 = 12;
const PAUSE_REBOOT: u16 = 13;
const RESUME: u16 = 14;
const SETTINGS: u16 = 15;
const ABOUT: u16 = 16;
const EXIT: u16 = 17;
const CANCEL_SHUTDOWN: u16 = 18;

fn main() {
    if let Err(error) = start() {
        gui::show_error(&format!("Не удалось запустить интерфейс IdleOff.\n{error}"));
    }
}

fn start() -> io::Result<()> {
    let Some(_instance) = gui::single_instance(r"Local\IdleOff.Tray")? else {
        return Ok(());
    };
    let mut app = Tray {
        taskbar_created: gui::registered_message("TaskbarCreated")?,
        status: None,
        icon: None,
        settings: None,
    };
    gui::run("IdleOff.Tray", "Настройки IdleOff", &mut app)
}

struct Tray {
    taskbar_created: u32,
    status: Option<Status>,
    icon: Option<TrayIcon>,
    settings: Option<Settings>,
}

impl Tray {
    fn refresh(&mut self, window: Window) {
        self.status = match exchange(Request::GetStatus) {
            Ok(Reply::Status(status)) => Some(status),
            _ => None,
        };
        let color = match self.status.map(|s| s.mode) {
            None => IconColor::Disconnected,
            Some(Mode::Active) => IconColor::Green,
            Some(Mode::Disabled) => IconColor::Gray,
            Some(Mode::Paused | Mode::Waiting) => IconColor::Yellow,
            Some(Mode::Warning | Mode::ShuttingDown) => IconColor::Red,
        };
        let tip = match self.status.and_then(|s| s.remaining_seconds) {
            Some(remaining) => format!(
                "IdleOff — {}\nДо выключения {}",
                mode(self.status),
                duration(Some(remaining))
            ),
            None => format!("IdleOff — {}", mode(self.status)),
        };
        if let Some(icon) = &mut self.icon {
            if icon.update(color, &tip).is_ok() {
                return;
            }
            self.icon = None;
        }
        // Explorer can be unavailable during logon or while restarting.
        self.icon = TrayIcon::add(window, color, &tip).ok();
    }

    fn menu(&mut self, window: Window, x: i32, y: i32) -> io::Result<()> {
        self.refresh(window);
        let status = self.status;
        let menu = Menu::new()?;
        let running = status.is_some();
        let enabled = status.is_some_and(|s| s.enabled);
        menu.item(0, &format!("IdleOff — {}", mode(status)), false, false)?;
        menu.item(
            0,
            &format!(
                "Бездействие  {}",
                duration(status.and_then(|s| s.idle_seconds))
            ),
            false,
            false,
        )?;
        menu.item(
            0,
            &format!(
                "До выключения  {}",
                duration(status.and_then(|s| s.remaining_seconds))
            ),
            false,
            false,
        )?;
        menu.separator()?;
        menu.item(TOGGLE, "Автоматическое выключение", running, enabled)?;
        menu.item(PAUSE_30, "Приостановить на 30 минут", running, false)?;
        menu.item(PAUSE_60, "Приостановить на 1 час", running, false)?;
        menu.item(
            PAUSE_REBOOT,
            "Приостановить до перезагрузки",
            running,
            false,
        )?;
        menu.item(RESUME, "Возобновить мониторинг", running, false)?;
        if status.is_some_and(|s| {
            matches!(s.mode, Mode::Warning | Mode::ShuttingDown) && s.remaining_seconds != Some(0)
        }) {
            menu.item(CANCEL_SHUTDOWN, "Отменить выключение", true, false)?;
        }
        menu.separator()?;
        menu.item(SETTINGS, "Настройки…", running, false)?;
        menu.item(ABOUT, "О программе", true, false)?;
        menu.item(EXIT, "Закрыть интерфейс", true, false)?;
        let choice = menu.show(window, x, y)?;
        match choice {
            TOGGLE => {
                self.modify(window, Request::SetEnabled(!enabled));
            }
            PAUSE_30 => {
                self.modify(window, Request::Pause(Pause::Minutes30));
            }
            PAUSE_60 => {
                self.modify(window, Request::Pause(Pause::Hour));
            }
            PAUSE_REBOOT => {
                self.modify(window, Request::Pause(Pause::UntilReboot));
            }
            RESUME => {
                self.modify(window, Request::Resume);
            }
            CANCEL_SHUTDOWN => {
                self.modify(window, Request::CancelShutdown);
            }
            SETTINGS => self.show_settings(window)?,
            ABOUT => window.message(
                "О программе IdleOff",
                concat!(
                    "IdleOff ",
                    env!("CARGO_PKG_VERSION"),
                    "\nАвтоматическое выключение Windows после периода бездействия."
                ),
                false,
            ),
            EXIT => window.quit(),
            _ => {}
        }
        Ok(())
    }

    fn modify(&mut self, window: Window, request: Request) -> bool {
        let result = exchange(request).and_then(|reply| match reply {
            Reply::Ok => Ok(()),
            _ => Err(io::Error::other("Неожиданный ответ службы.")),
        });
        if let Err(error) = result {
            window.message("IdleOff", &error.to_string(), true);
            self.refresh(window);
            false
        } else {
            self.refresh(window);
            true
        }
    }

    fn show_settings(&mut self, window: Window) -> io::Result<()> {
        if window.visible() {
            window.show(true);
            return Ok(());
        }
        match exchange(Request::GetConfig) {
            Ok(Reply::Config(config, autorun)) => {
                if self.settings.is_none() {
                    self.settings = Some(Settings::new(window)?);
                }
                if let Some(settings) = &mut self.settings {
                    settings.load(config, autorun)?;
                    window.show(true);
                    settings.idle.focus();
                }
            }
            Ok(_) => window.message("IdleOff", "Неожиданный ответ службы.", true),
            Err(error) => window.message("IdleOff", &error.to_string(), true),
        }
        Ok(())
    }

    fn save_settings(&mut self, window: Window) {
        let Some(settings) = &self.settings else {
            return;
        };
        match settings.request() {
            Ok(request) => {
                if self.modify(window, request) {
                    window.hide();
                }
            }
            Err(message) => window.message("Настройки IdleOff", message, true),
        }
    }
}

impl App for Tray {
    fn event(&mut self, window: Window, event: Event) -> io::Result<()> {
        match event {
            Event::Init => {
                window.timer(2_000)?;
                self.refresh(window);
            }
            Event::Tick => self.refresh(window),
            Event::Dpi { x, y } => {
                if let Some(settings) = &mut self.settings {
                    settings.layout(window, Some((x, y)))?;
                }
            }
            Event::Custom(message) if message == self.taskbar_created => {
                self.icon = None;
                self.refresh(window);
            }
            Event::TrayMenu { x, y } => self.menu(window, x, y)?,
            Event::EndSession => window.quit(),
            Event::Close | Event::Command(2) => window.hide(),
            Event::Command(1) => self.save_settings(window),
            Event::Destroy => {
                self.icon = None;
            }
            _ => {}
        }
        Ok(())
    }
}

fn exchange(request: Request) -> io::Result<Reply> {
    let result = (|| {
        let name = service::installed_name(SERVICE, LEGACY_SERVICE)?;
        let mut client = pipe::Client::connect(PIPE, service::server_pid(name)?)?;
        let mut stream = client.stream();
        request.write(&mut stream)?;
        Reply::read(&mut stream, request.command())
    })()
    .map_err(|error: io::Error| {
        io::Error::other(format!("Связь со службой IdleOff недоступна.\n{error}"))
    })?;
    match result {
        Reply::Error(failure) => Err(io::Error::other(match failure {
            Failure::AccessDenied => "У текущего сеанса нет доступа к этой операции.",
            Failure::Storage => "Служба не смогла сохранить настройки.",
            Failure::InvalidState => "Действие недоступно в текущем состоянии.",
            Failure::Unavailable => "Служба временно не может выполнить действие.",
        })),
        reply => Ok(reply),
    }
}

fn mode(status: Option<Status>) -> String {
    let (mode, dry_run) = match status {
        None => return "нет связи со службой".into(),
        Some(status) => (status.mode, status.dry_run),
    };
    let title = match mode {
        Mode::Active => "мониторинг активен",
        Mode::Disabled => "мониторинг отключён",
        Mode::Paused => "мониторинг приостановлен",
        Mode::Waiting => "ожидание данных или готовности Windows",
        Mode::Warning => "предстоящее выключение",
        Mode::ShuttingDown => "выключение запрошено",
    };
    if dry_run {
        format!("{title} (диагностика)")
    } else {
        title.into()
    }
}

fn duration(seconds: Option<u32>) -> String {
    let Some(seconds) = seconds else {
        return "—".into();
    };
    if seconds >= 3600 {
        format!(
            "{} ч {:02} мин {:02} с",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else if seconds >= 60 {
        format!("{} мин {:02} с", seconds / 60, seconds % 60)
    } else {
        format!("{seconds} с")
    }
}

struct Settings {
    idle_label: Control,
    idle: Control,
    warn_label: Control,
    warn_seconds: Control,
    warning: Control,
    force: Control,
    unattended: Control,
    autorun: Control,
    save: Control,
    cancel: Control,
    font: Option<Font>,
}

impl Settings {
    fn new(window: Window) -> io::Result<Self> {
        let mut settings = Self {
            idle_label: window.control(ControlType::Label, "Время бездействия, мин", 0)?,
            idle: window.control(ControlType::Edit, "", 100)?,
            warn_label: window.control(ControlType::Label, "Время предупреждения, с", 0)?,
            warn_seconds: window.control(ControlType::Edit, "", 101)?,
            warning: window.control(ControlType::Check, "Показывать предупреждение", 102)?,
            force: window.control(
                ControlType::Check,
                "Принудительно закрывать приложения",
                103,
            )?,
            unattended: window.control(
                ControlType::Check,
                "Выключать, если никто не вошёл в Windows",
                104,
            )?,
            autorun: window.control(
                ControlType::Check,
                "Запускать интерфейс при входе в Windows",
                105,
            )?,
            save: window.control(ControlType::DefaultButton, "Сохранить", 1)?,
            cancel: window.control(ControlType::Button, "Отмена", 2)?,
            font: None,
        };
        settings.layout(window, None)?;
        Ok(settings)
    }

    fn layout(&mut self, window: Window, at: Option<(i32, i32)>) -> io::Result<()> {
        let font = Font::new(window)?;
        window.resize(438, 258, at)?;
        for (control, x, y, w, h) in [
            (self.idle_label, 18, 22, 282, 20),
            (self.idle, 318, 18, 102, 26),
            (self.warn_label, 18, 58, 282, 20),
            (self.warn_seconds, 318, 54, 102, 26),
            (self.warning, 18, 94, 402, 22),
            (self.force, 18, 122, 402, 22),
            (self.unattended, 18, 150, 402, 22),
            (self.autorun, 18, 178, 402, 22),
            (self.save, 198, 214, 106, 30),
            (self.cancel, 314, 214, 106, 30),
        ] {
            control.layout(&font, x, y, w, h)?;
        }
        self.font = Some(font);
        Ok(())
    }

    fn load(&mut self, config: Config, autorun: bool) -> io::Result<()> {
        let value = format!("{:.6}", f64::from(config.idle_seconds) / 60.0);
        self.idle
            .set_text(value.trim_end_matches('0').trim_end_matches('.'))?;
        self.warn_seconds
            .set_text(&config.warning_seconds.to_string())?;
        self.warning.set_checked(config.warning_enabled);
        self.force.set_checked(config.force);
        self.unattended.set_checked(config.without_login);
        self.autorun.set_checked(autorun);
        Ok(())
    }

    fn request(&self) -> Result<Request, &'static str> {
        let idle_seconds = minutes(&self.idle.text())
            .ok_or("Введите время бездействия от 1 секунды до 10 080 минут.")?;
        let warning_seconds = self
            .warn_seconds
            .text()
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|seconds| (1..=MAX_IDLE_SECONDS).contains(seconds))
            .ok_or("Введите время предупреждения от 1 до 604 800 секунд.")?;
        let config = Config {
            enabled: true,
            idle_seconds,
            warning_enabled: self.warning.checked(),
            warning_seconds,
            force: self.force.checked(),
            without_login: self.unattended.checked(),
        };
        if !config.valid() {
            return Err("Время предупреждения должно быть не больше времени бездействия.");
        }
        Ok(Request::SetConfig(config, self.autorun.checked()))
    }
}

fn minutes(input: &str) -> Option<u32> {
    let minutes = input.trim().replace(',', ".").parse::<f64>().ok()?;
    let seconds = (minutes * 60.0).round();
    (1.0..=f64::from(MAX_IDLE_SECONDS))
        .contains(&seconds)
        .then_some(seconds as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_fractional_minutes_for_diagnostics() {
        assert_eq!(minutes("30"), Some(1800));
        assert_eq!(minutes("0,016667"), Some(1));
        assert_eq!(minutes("0.5"), Some(30));
        assert_eq!(minutes("NaN"), None);
        assert_eq!(minutes("10081"), None);
    }
}
