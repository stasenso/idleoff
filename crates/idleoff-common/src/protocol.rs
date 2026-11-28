use crate::config::{Config, Schedule};
use std::io::{self, Read, Write};

pub const PIPE: &str = r"\\.\pipe\IdleOff";
pub const SERVICE: &str = "IdleOffService";
pub const LEGACY_SERVICE: &str = "IdleOff";
const VERSION: u16 = 2;
const RESPONSE: u16 = 0x8000;
const HEADER: usize = 12;
const MAX_BODY: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub enum Command {
    GetStatus = 1,
    GetConfig,
    SetConfig,
    SetEnabled,
    ReportActivity,
    CancelShutdown,
    Pause,
    Resume,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid IdleOff protocol message",
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    GetStatus,
    GetConfig,
    SetConfig(Config, bool),
    SetEnabled(bool),
    ReportActivity { observed: u64, last_input: u64 },
    CancelShutdown,
    Pause(Pause),
    Resume,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pause {
    Minutes30,
    Hour,
    UntilReboot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Mode {
    Active = 0,
    Disabled,
    Paused,
    Waiting,
    Warning,
    ShuttingDown,
    OutsideSchedule,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Status {
    pub mode: Mode,
    pub idle_seconds: Option<u32>,
    pub remaining_seconds: Option<u32>,
    pub enabled: bool,
    pub dry_run: bool,
    pub schedule: Schedule,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Failure {
    AccessDenied = 1,
    Storage,
    InvalidState,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reply {
    Ok,
    Status(Status),
    Config(Config, bool),
    Error(Failure),
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn double_word(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

fn boolean(n: u32) -> io::Result<bool> {
    match n {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(invalid()),
    }
}

fn decode_config(body: &[u8]) -> io::Result<(Config, bool)> {
    let config =
        Config::from_words(std::array::from_fn(|i| word(body, i * 4))).ok_or_else(invalid)?;
    Ok((config, boolean(word(body, 20))?))
}

fn encode_words(body: &mut [u8], words: &[u32]) {
    for (slot, word) in body.chunks_exact_mut(4).zip(words) {
        slot.copy_from_slice(&word.to_le_bytes());
    }
}

fn encode_config(body: &mut [u8], config: Config, autorun: bool) {
    encode_words(body, &config.words());
    encode_words(&mut body[20..], &[autorun.into()]);
}

fn read_frame(reader: &mut impl Read, response: bool) -> io::Result<(u16, [u8; MAX_BODY], usize)> {
    let mut header = [0; HEADER];
    reader.read_exact(&mut header)?;
    let code = u16::from_le_bytes([header[6], header[7]]);
    let size = word(&header, 8) as usize;
    if &header[..4] != b"IDOF"
        || u16::from_le_bytes([header[4], header[5]]) != VERSION
        || (code & RESPONSE != 0) != response
        || size > MAX_BODY
    {
        return Err(invalid());
    }
    let mut body = [0; MAX_BODY];
    reader.read_exact(&mut body[..size])?;
    Ok((code & !RESPONSE, body, size))
}

fn write_frame(writer: &mut impl Write, code: u16, body: &[u8]) -> io::Result<()> {
    let mut frame = [0; HEADER + MAX_BODY];
    frame[..4].copy_from_slice(b"IDOF");
    frame[4..6].copy_from_slice(&VERSION.to_le_bytes());
    frame[6..8].copy_from_slice(&code.to_le_bytes());
    frame[8..12].copy_from_slice(&(body.len() as u32).to_le_bytes());
    frame[HEADER..HEADER + body.len()].copy_from_slice(body);
    writer.write_all(&frame[..HEADER + body.len()])
}

impl Request {
    pub fn command(self) -> Command {
        match self {
            Self::GetStatus => Command::GetStatus,
            Self::GetConfig => Command::GetConfig,
            Self::SetConfig(..) => Command::SetConfig,
            Self::SetEnabled(_) => Command::SetEnabled,
            Self::ReportActivity { .. } => Command::ReportActivity,
            Self::CancelShutdown => Command::CancelShutdown,
            Self::Pause(_) => Command::Pause,
            Self::Resume => Command::Resume,
        }
    }

    pub fn read(reader: &mut impl Read) -> io::Result<Self> {
        let (code, body, size) = read_frame(reader, false)?;
        let request = match (code, size) {
            (1, 0) => Self::GetStatus,
            (2, 0) => Self::GetConfig,
            (3, 24) => {
                let (config, autorun) = decode_config(&body)?;
                Self::SetConfig(config, autorun)
            }
            (4, 4) => Self::SetEnabled(boolean(word(&body, 0))?),
            (5, 16) => Self::ReportActivity {
                observed: double_word(&body, 0),
                last_input: double_word(&body, 8),
            },
            (6, 0) => Self::CancelShutdown,
            (7, 4) => Self::Pause(match word(&body, 0) {
                1 => Pause::Minutes30,
                2 => Pause::Hour,
                3 => Pause::UntilReboot,
                _ => return Err(invalid()),
            }),
            (8, 0) => Self::Resume,
            _ => return Err(invalid()),
        };
        Ok(request)
    }

    pub fn write(self, writer: &mut impl Write) -> io::Result<()> {
        let mut body = [0; MAX_BODY];
        let size = match self {
            Self::SetConfig(config, autorun) => {
                encode_config(&mut body, config, autorun);
                24
            }
            Self::SetEnabled(enabled) => {
                encode_words(&mut body, &[enabled.into()]);
                4
            }
            Self::ReportActivity {
                observed,
                last_input,
            } => {
                body[..8].copy_from_slice(&observed.to_le_bytes());
                body[8..16].copy_from_slice(&last_input.to_le_bytes());
                16
            }
            Self::Pause(pause) => {
                let value = match pause {
                    Pause::Minutes30 => 1,
                    Pause::Hour => 2,
                    Pause::UntilReboot => 3,
                };
                encode_words(&mut body, &[value]);
                4
            }
            _ => 0,
        };
        write_frame(writer, self.command() as u16, &body[..size])
    }
}

impl Reply {
    pub fn read(reader: &mut impl Read, command: Command) -> io::Result<Self> {
        let (code, body, size) = read_frame(reader, true)?;
        if code != command as u16 || size < 4 {
            return Err(invalid());
        }
        let result = word(&body, 0);
        if result != 0 {
            if size != 4 {
                return Err(invalid());
            }
            return Ok(Self::Error(match result {
                1 => Failure::AccessDenied,
                2 => Failure::Storage,
                3 => Failure::InvalidState,
                4 => Failure::Unavailable,
                _ => return Err(invalid()),
            }));
        }
        match (command, size) {
            (Command::GetStatus | Command::ReportActivity, 28) => Ok(Self::Status(Status {
                mode: match word(&body, 4) {
                    0 => Mode::Active,
                    1 => Mode::Disabled,
                    2 => Mode::Paused,
                    3 => Mode::Waiting,
                    4 => Mode::Warning,
                    5 => Mode::ShuttingDown,
                    6 => Mode::OutsideSchedule,
                    _ => return Err(invalid()),
                },
                idle_seconds: optional(word(&body, 8)),
                remaining_seconds: optional(word(&body, 12)),
                enabled: match word(&body, 16) {
                    0..=3 => word(&body, 16) & 1 != 0,
                    _ => return Err(invalid()),
                },
                dry_run: word(&body, 16) & 2 != 0,
                schedule: Schedule::new(word(&body, 20), word(&body, 24)).ok_or_else(invalid)?,
            })),
            (Command::GetConfig, 28) => {
                let (config, autorun) = decode_config(&body[4..])?;
                Ok(Self::Config(config, autorun))
            }
            (Command::GetStatus | Command::ReportActivity | Command::GetConfig, _) => {
                Err(invalid())
            }
            (_, 4) => Ok(Self::Ok),
            _ => Err(invalid()),
        }
    }

    pub fn write(self, writer: &mut impl Write, command: Command) -> io::Result<()> {
        let mut body = [0; MAX_BODY];
        let size = match self {
            Self::Ok => 4,
            Self::Error(error) => {
                encode_words(&mut body, &[error as u32]);
                4
            }
            Self::Config(config, autorun) => {
                encode_config(&mut body[4..], config, autorun);
                28
            }
            Self::Status(status) => {
                let [start, end] = status.schedule.minutes();
                encode_words(
                    &mut body[4..],
                    &[
                        status.mode as u32,
                        status.idle_seconds.unwrap_or(u32::MAX),
                        status.remaining_seconds.unwrap_or(u32::MAX),
                        u32::from(status.enabled) | (u32::from(status.dry_run) << 1),
                        start,
                        end,
                    ],
                );
                28
            }
        };
        write_frame(writer, command as u16 | RESPONSE, &body[..size])
    }
}

fn optional(value: u32) -> Option<u32> {
    (value != u32::MAX).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_requests_and_response() {
        for request in [
            Request::GetStatus,
            Request::GetConfig,
            Request::SetConfig(Config::default(), true),
            Request::SetEnabled(false),
            Request::ReportActivity {
                observed: 1 << 34,
                last_input: 17,
            },
            Request::CancelShutdown,
            Request::Pause(Pause::UntilReboot),
            Request::Resume,
        ] {
            let mut wire = Vec::new();
            request.write(&mut wire).unwrap();
            assert_eq!(Request::read(&mut wire.as_slice()).unwrap(), request);
        }
        let config = Config {
            schedule: Schedule::new(60, 120).unwrap(),
            ..Config::default()
        };
        let config_reply = Reply::Config(config, false);
        let mut wire = Vec::new();
        config_reply.write(&mut wire, Command::GetConfig).unwrap();
        assert_eq!(
            Reply::read(&mut wire.as_slice(), Command::GetConfig).unwrap(),
            config_reply
        );

        let status = Reply::Status(Status {
            mode: Mode::OutsideSchedule,
            idle_seconds: None,
            remaining_seconds: None,
            enabled: true,
            dry_run: true,
            schedule: config.schedule,
        });
        let mut wire = Vec::new();
        status.write(&mut wire, Command::GetStatus).unwrap();
        assert_eq!(
            Reply::read(&mut wire.as_slice(), Command::GetStatus).unwrap(),
            status
        );
        assert!(Reply::read(&mut wire.as_slice(), Command::Pause).is_err());
    }

    #[test]
    fn rejects_bad_frames() {
        let mut wire = Vec::new();
        Request::SetEnabled(true).write(&mut wire).unwrap();
        for (offset, byte) in [(0, 0), (4, 1), (6, 99), (7, 128), (8, 33), (12, 2)] {
            let mut bad = wire.clone();
            bad[offset] = byte;
            assert!(Request::read(&mut bad.as_slice()).is_err());
        }
        assert!(Request::read(&mut &wire[..wire.len() - 1]).is_err());

        wire.clear();
        Request::SetConfig(Config::default(), false)
            .write(&mut wire)
            .unwrap();
        wire[28..32].copy_from_slice(&1440u32.to_le_bytes());
        assert!(Request::read(&mut wire.as_slice()).is_err());
    }
}
