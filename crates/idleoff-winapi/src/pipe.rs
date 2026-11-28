use crate::{security, types::*};
use std::{
    io::{self, Read, Write},
    mem, ptr,
    time::{Duration, Instant},
};

const OVERLAPPED_FLAG: u32 = 0x4000_0000;
const DEADLINE: Duration = Duration::from_millis(850);

#[repr(C)]
struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: u64,
    event: Raw,
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateNamedPipeW(
        name: *const u16,
        access: u32,
        mode: u32,
        instances: u32,
        out_size: u32,
        in_size: u32,
        timeout: u32,
        attributes: *const Attributes,
    ) -> Raw;
    fn ConnectNamedPipe(pipe: Raw, state: *mut Overlapped) -> i32;
    fn DisconnectNamedPipe(pipe: Raw) -> i32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        attributes: *const Attributes,
        creation: u32,
        flags: u32,
        template: Raw,
    ) -> Raw;
    fn CreateEventW(
        attributes: *const Attributes,
        manual: i32,
        initial: i32,
        name: *const u16,
    ) -> Raw;
    fn ResetEvent(event: Raw) -> i32;
    fn SetEvent(event: Raw) -> i32;
    fn WaitForMultipleObjects(count: u32, handles: *const Raw, all: i32, millis: u32) -> u32;
    fn ReadFile(handle: Raw, buffer: Raw, len: u32, size: *mut u32, state: *mut Overlapped) -> i32;
    fn WriteFile(
        handle: Raw,
        buffer: *const u8,
        len: u32,
        size: *mut u32,
        state: *mut Overlapped,
    ) -> i32;
    fn CancelIoEx(handle: Raw, state: *mut Overlapped) -> i32;
    fn GetOverlappedResult(handle: Raw, state: *mut Overlapped, size: *mut u32, wait: i32) -> i32;
    fn GetNamedPipeClientProcessId(handle: Raw, pid: *mut u32) -> i32;
    fn GetNamedPipeClientSessionId(handle: Raw, session: *mut u32) -> i32;
    fn GetNamedPipeServerProcessId(handle: Raw, pid: *mut u32) -> i32;
}

struct Io {
    handle: Handle,
    event: Handle,
}

pub struct StopEvent(Handle);

impl StopEvent {
    pub fn new() -> io::Result<Self> {
        Ok(Self(Handle::new(unsafe {
            CreateEventW(ptr::null(), 1, 0, ptr::null())
        })?))
    }

    pub fn signal(&self) -> io::Result<()> {
        check(unsafe { SetEvent(self.0.raw()) })
    }

    pub fn signaled(&self) -> bool {
        self.0.wait(0).unwrap_or(true)
    }

    fn wait_for_io(&self, io: &Handle) -> io::Result<bool> {
        let handles = [self.0.raw(), io.raw()];
        match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, u32::MAX) } {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

impl Io {
    fn new(handle: Handle) -> io::Result<Self> {
        let event = Handle::new(unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) })?;
        Ok(Self { handle, event })
    }

    fn operation(
        &self,
        start: impl FnOnce(Raw, *mut Overlapped) -> i32,
        wait: impl FnOnce(&Handle) -> io::Result<bool>,
        connect: bool,
    ) -> io::Result<u32> {
        check(unsafe { ResetEvent(self.event.raw()) })?;
        let mut state = Overlapped {
            internal: 0,
            internal_high: 0,
            offset: 0,
            event: self.event.raw(),
        };
        let raw = self.handle.raw();
        let mut size = 0;
        if start(raw, &mut state) == 0 {
            match error_code() {
                535 if connect => return Ok(0), // Client connected before ConnectNamedPipe.
                997 => {}
                error => return Err(io::Error::from_raw_os_error(error as i32)),
            }
            let ready = wait(&self.event);
            if !matches!(ready, Ok(true)) {
                // Drain cancellation before the stack-backed OVERLAPPED or buffer can go away.
                unsafe {
                    CancelIoEx(raw, &mut state);
                    GetOverlappedResult(raw, &mut state, &mut size, 1);
                }
                ready?;
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "IdleOff pipe deadline",
                ));
            }
        }
        check(unsafe { GetOverlappedResult(raw, &mut state, &mut size, 0) })?;
        Ok(size)
    }
}

pub struct Listener(Io);

impl Listener {
    pub fn bind(name: &str, first: bool, instances: u32) -> io::Result<Self> {
        // Data read/write, read attributes for PID checks, and SYNCHRONIZE.
        // FILE_APPEND_DATA would grant FILE_CREATE_PIPE_INSTANCE on a named pipe.
        let sd = security::descriptor(
            "D:P(A;;GA;;;SY)(A;;0x100083;;;BA)(A;;0x100083;;;IU)(A;;0x100083;;;S-1-5-14)",
        )?;
        let attributes = Attributes {
            size: mem::size_of::<Attributes>() as u32,
            descriptor: sd.0,
            inherit: 0,
        };
        let flags = 3 | OVERLAPPED_FLAG | if first { 0x0008_0000 } else { 0 };
        let pipe = Handle::new(unsafe {
            CreateNamedPipeW(
                wide(name).as_ptr(),
                flags,
                8,
                instances,
                512,
                512,
                250,
                &attributes,
            )
        })?;
        Ok(Self(Io::new(pipe)?))
    }

    pub fn accept(&mut self, stop: &StopEvent) -> io::Result<Connection<'_>> {
        let result = self.0.operation(
            |raw, state| unsafe { ConnectNamedPipe(raw, state) },
            |event| stop.wait_for_io(event),
            true,
        );
        if let Err(error) = result {
            unsafe { DisconnectNamedPipe(self.0.handle.raw()) };
            return Err(error);
        }
        Ok(Connection {
            io: &self.0,
            deadline: Instant::now() + DEADLINE,
        })
    }
}

pub struct Client(Io);
impl Client {
    pub fn connect(name: &str, expected_pid: u32) -> io::Result<Self> {
        let handle = Handle::new(unsafe {
            CreateFileW(
                wide(name).as_ptr(),
                0x100083,
                0,
                ptr::null(),
                3,
                OVERLAPPED_FLAG | 0x0010_0000 | 0x0001_0000,
                ptr::null_mut(),
            )
        })?;
        let mut pid = 0;
        check(unsafe { GetNamedPipeServerProcessId(handle.raw(), &mut pid) })?;
        if pid != expected_pid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "pipe is not owned by the SCM service",
            ));
        }
        Ok(Self(Io::new(handle)?))
    }

    pub fn stream(&mut self) -> Stream<'_> {
        Stream {
            io: &self.0,
            deadline: Instant::now() + DEADLINE,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Peer {
    pub pid: u32,
    pub session: u32,
    pub interactive: bool,
}

pub struct Connection<'a> {
    io: &'a Io,
    deadline: Instant,
}

impl Connection<'_> {
    pub fn stream(&mut self) -> Stream<'_> {
        Stream {
            io: self.io,
            deadline: self.deadline,
        }
    }

    pub fn peer(&self) -> io::Result<Peer> {
        let handle = self.io.handle.raw();
        let (token_session, interactive) = security::interactive_client(handle)?;
        let (mut pid, mut session) = (0, 0);
        check(unsafe { GetNamedPipeClientProcessId(handle, &mut pid) })?;
        check(unsafe { GetNamedPipeClientSessionId(handle, &mut session) })?;
        if session != token_session {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "pipe session mismatch",
            ));
        }
        Ok(Peer {
            pid,
            session,
            interactive,
        })
    }

    /// Keep the instance alive until the client has read the reply and closed its handle.
    pub fn wait_for_close(&mut self) {
        let _ = self.stream().read(&mut [0]);
    }
}

impl Drop for Connection<'_> {
    fn drop(&mut self) {
        unsafe { DisconnectNamedPipe(self.io.handle.raw()) };
    }
}

pub struct Stream<'a> {
    io: &'a Io,
    deadline: Instant,
}

impl Stream<'_> {
    fn wait(&self, event: &Handle) -> io::Result<bool> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        event.wait(remaining.as_millis() as u32)
    }
}

impl Read for Stream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let len =
            u32::try_from(buf.len()).map_err(|_| io::Error::other("pipe transfer too large"))?;
        self.io
            .operation(
                |raw, state| unsafe {
                    ReadFile(raw, buf.as_mut_ptr().cast(), len, ptr::null_mut(), state)
                },
                |event| self.wait(event),
                false,
            )
            .map(|size| size as usize)
    }
}

impl Write for Stream<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let len =
            u32::try_from(buf.len()).map_err(|_| io::Error::other("pipe transfer too large"))?;
        self.io
            .operation(
                |raw, state| unsafe { WriteFile(raw, buf.as_ptr(), len, ptr::null_mut(), state) },
                |event| self.wait(event),
                false,
            )
            .map(|size| size as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::current_pid;

    #[test]
    fn local_pipe_round_trip_and_kernel_identity() -> io::Result<()> {
        let pid = current_pid();
        let name = format!(r"\\.\pipe\IdleOff.Test.{pid}");
        let mut listener = Listener::bind(&name, true, 1).expect("CreateNamedPipeW");
        let mut client = Client::connect(&name, pid).expect("connect and verify server PID");
        let worker = std::thread::spawn(move || -> io::Result<()> {
            let mut peer = listener.accept(&StopEvent::new()?)?;
            let mut payload = [0; 4];
            peer.stream().read_exact(&mut payload)?;
            assert_eq!(payload, *b"ping");
            let identity = peer.peer()?;
            assert_eq!(identity.pid, pid);
            if std::env::var_os("SESSIONNAME").is_some() {
                assert!(identity.interactive);
            }
            peer.stream().write_all(b"pong")?;
            peer.wait_for_close();
            Ok(())
        });
        let mut payload = [0; 4];
        let mut stream = client.stream();
        stream.write_all(b"ping")?;
        stream.read_exact(&mut payload)?;
        assert_eq!(payload, *b"pong");
        drop(client);
        worker.join().expect("pipe worker panicked")
    }
}
