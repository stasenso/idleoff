#![windows_subsystem = "windows"]

use idleoff_common::{
    protocol::{Mode, Reply, Request, LEGACY_SERVICE, PIPE, SERVICE},
    time::InputClock,
};
use idleoff_winapi::{
    gui::{self, App, Control, ControlType, Event, Font, Window},
    pipe, power, service,
};
use std::io;

fn main() {
    let mut agent = Agent {
        clock: InputClock::default(),
        warning: None,
    };
    // The service detects an exited or unresponsive agent and records the session.
    let _ = gui::run(
        "IdleOff.Agent",
        "IdleOff — выключение компьютера",
        &mut agent,
    );
}

struct Agent {
    clock: InputClock,
    warning: Option<Warning>,
}

impl Agent {
    fn report(&mut self, window: Window) -> io::Result<()> {
        let request = power::last_input().map(|(observed, tick)| Request::ReportActivity {
            observed,
            last_input: self.clock.observe(observed, tick),
        });
        let seconds = match request.and_then(exchange) {
            Ok(Reply::Status(status))
                if matches!(status.mode, Mode::Warning | Mode::ShuttingDown) =>
            {
                status
                    .remaining_seconds
                    .filter(|&seconds| seconds > 0)
                    .map(|seconds| (seconds, status.dry_run))
            }
            _ => None,
        };
        if let Some((seconds, dry_run)) = seconds {
            if self.warning.is_none() {
                self.warning = Some(Warning::new(window)?);
            }
            if let Some(warning) = &self.warning {
                let heading = if dry_run {
                    "Диагностика IdleOff"
                } else {
                    "Компьютер скоро выключится"
                };
                warning.text.set_text(heading)?;
                warning
                    .timer
                    .set_text(&format!("Осталось {} с. Действие можно отменить.", seconds))?;
                if !window.visible() {
                    window.show(false);
                }
            }
        } else {
            window.hide();
        }
        Ok(())
    }

    fn cancel(&mut self, window: Window) -> io::Result<()> {
        if matches!(exchange(Request::CancelShutdown), Ok(Reply::Ok)) {
            window.hide();
        } else {
            self.report(window)?;
        }
        Ok(())
    }
}

impl App for Agent {
    fn event(&mut self, window: Window, event: Event) -> io::Result<()> {
        match event {
            Event::Init => window.timer(1_000)?,
            Event::Tick => self.report(window)?,
            Event::Command(1 | 2) | Event::Close => self.cancel(window)?,
            Event::Dpi { x, y } => {
                if let Some(warning) = &mut self.warning {
                    warning.layout(window, Some((x, y)))?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn exchange(request: Request) -> io::Result<Reply> {
    let name = service::installed_name(SERVICE, LEGACY_SERVICE)?;
    let mut client = pipe::Client::connect(PIPE, service::server_pid(name)?)?;
    let mut stream = client.stream();
    request.write(&mut stream)?;
    Reply::read(&mut stream, request.command())
}

struct Warning {
    text: Control,
    timer: Control,
    cancel: Control,
    font: Option<Font>,
}

impl Warning {
    fn new(window: Window) -> io::Result<Self> {
        let mut warning = Self {
            text: window.control(ControlType::Label, "", 0)?,
            timer: window.control(ControlType::Label, "", 0)?,
            cancel: window.control(ControlType::DefaultButton, "Отменить выключение", 1)?,
            font: None,
        };
        warning.layout(window, None)?;
        window.topmost()?;
        Ok(warning)
    }

    fn layout(&mut self, window: Window, at: Option<(i32, i32)>) -> io::Result<()> {
        let font = Font::new(window)?;
        window.resize(410, 128, at)?;
        self.text.layout(&font, 18, 16, 374, 22)?;
        self.timer.layout(&font, 18, 44, 374, 24)?;
        self.cancel.layout(&font, 193, 82, 199, 30)?;
        self.font = Some(font);
        Ok(())
    }
}
