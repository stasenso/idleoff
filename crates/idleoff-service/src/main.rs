mod model;
mod runtime;
mod store;

use idleoff_common::{
    config::{Config, MAX_IDLE_SECONDS},
    protocol::{Reply, Request, LEGACY_SERVICE, PIPE, SERVICE},
};
use idleoff_winapi::{eventlog, pipe, process, registry::Key, security, service};
use std::{
    env, fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use store::{Settings, Store};

const BINARIES: [&str; 3] = [
    "idleoff-service.exe",
    "idleoff-agent.exe",
    "idleoff-tray.exe",
];
const USAGE: &str = "IdleOff\n  --install [--dry-run] [--idle-seconds N]\n  --uninstall [--keep-settings]\n  --start\n  --stop\n  --status";

fn main() {
    if let Err(error) = entry() {
        eprintln!("IdleOff: {error}");
        std::process::exit(1);
    }
}

fn entry() -> io::Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [] => runtime::dispatch(LEGACY_SERVICE, false),
        [arg] if arg == "--dry-run" => runtime::dispatch(LEGACY_SERVICE, true),
        [arg] if arg == "--msi" => runtime::dispatch(SERVICE, false),
        [arg] if arg == "--help" || arg == "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        [arg] if arg == "--start" => {
            service::start(service::installed_name(SERVICE, LEGACY_SERVICE)?)
        }
        [arg] if arg == "--stop" => {
            service::stop(service::installed_name(SERVICE, LEGACY_SERVICE)?)
        }
        [arg] if arg == "--status" => {
            let name = service::installed_name(SERVICE, LEGACY_SERVICE)?;
            let state = match service::state(name) {
                Ok(state) => state,
                Err(error) if error.raw_os_error() == Some(1060) => "not installed",
                Err(error) => return Err(error),
            };
            println!("IdleOff: {state}");
            if state == "running" {
                let mut client = pipe::Client::connect(PIPE, service::server_pid(name)?)?;
                let mut stream = client.stream();
                Request::GetStatus.write(&mut stream)?;
                if let Reply::Status(status) =
                    Reply::read(&mut stream, Request::GetStatus.command())?
                {
                    println!("{status:?}");
                }
            }
            Ok(())
        }
        [arg] if arg == "--uninstall" => uninstall(false),
        [arg, option] if arg == "--uninstall" && option == "--keep-settings" => uninstall(true),
        [arg, options @ ..] if arg == "--install" => parse_install(options),
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
    }
}

fn parse_install(mut options: &[String]) -> io::Result<()> {
    let mut dry_run = false;
    let mut idle = None;
    while let [option, rest @ ..] = options {
        match (option.as_str(), rest) {
            ("--dry-run", _) if !dry_run => {
                dry_run = true;
                options = rest;
            }
            ("--idle-seconds", [value, remaining @ ..]) if idle.is_none() => {
                idle = value
                    .parse::<u32>()
                    .ok()
                    .filter(|value| (1..=MAX_IDLE_SECONDS).contains(value));
                if idle.is_none() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "--idle-seconds is out of range",
                    ));
                }
                options = remaining;
            }
            _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
        }
    }
    install(dry_run, idle)
}

fn install_path() -> io::Result<PathBuf> {
    Ok(process::program_files()?.join("IdleOff"))
}

fn install(dry_run: bool, idle: Option<u32>) -> io::Result<()> {
    security::require_admin()?;
    let name = service::installed_name(SERVICE, LEGACY_SERVICE)?;
    match service::state(name) {
        Err(error) if error.raw_os_error() == Some(1060) => {}
        Err(error) => return Err(error),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "IdleOff is already installed",
            ))
        }
    }
    let executable = env::current_exe()?;
    let source = executable
        .parent()
        .ok_or_else(|| io::Error::other("package directory is missing"))?;
    let dir = install_path()?;
    process::create_install_dir(&dir)?;
    let result = install_files(source, &executable, &dir, dry_run, idle);
    if let Err(error) = result {
        for cleanup in [Key::remove(eventlog::SOURCE_KEY), Key::remove(store::ROOT)] {
            if let Err(cleanup) = cleanup {
                eprintln!("IdleOff rollback: {cleanup}");
            }
        }
        for file in BINARIES {
            if let Err(cleanup) = fs::remove_file(dir.join(file)) {
                if cleanup.kind() != io::ErrorKind::NotFound {
                    eprintln!("IdleOff rollback: {cleanup}");
                }
            }
        }
        if let Err(cleanup) = fs::remove_dir(&dir) {
            eprintln!("IdleOff rollback: {cleanup}");
        }
        return Err(error);
    }
    println!("Installed IdleOff in {}", dir.display());
    Ok(())
}

fn install_files(
    source: &Path,
    executable: &Path,
    dir: &Path,
    dry_run: bool,
    idle: Option<u32>,
) -> io::Result<()> {
    install_executable(executable, &dir.join(BINARIES[0]))?;
    for file in &BINARIES[1..] {
        install_executable(&source.join(file), &dir.join(file))?;
    }
    let service_image = dir.join(BINARIES[0]);
    let service_image = service_image
        .to_str()
        .ok_or_else(|| io::Error::other("invalid installation directory"))?;
    let source_key = Key::create(eventlog::SOURCE_KEY, false)?;
    source_key.set_string("EventMessageFile", service_image)?;
    source_key.set_dword("TypesSupported", 7)?;

    let store = Store::open()?;
    let mut config = Config::default();
    if let Some(idle) = idle {
        config.idle_seconds = idle;
        config.warning_seconds = config.warning_seconds.min(idle);
    }
    store.save(Settings {
        config,
        autorun: false,
    })?;
    let image = format!(
        "\"{service_image}\"{}",
        if dry_run { " --dry-run" } else { "" }
    );
    service::install(LEGACY_SERVICE, &image)
}

fn install_executable(from: &Path, to: &Path) -> io::Result<()> {
    // Keep the destination's inherited Program Files ACL.
    let mut input = fs::File::open(from)?;
    let mut output = fs::File::create_new(to)?;
    io::copy(&mut input, &mut output)?;
    output.sync_all()
}

fn uninstall(keep_settings: bool) -> io::Result<()> {
    security::require_admin()?;
    if service::installed_name(SERVICE, LEGACY_SERVICE)? == SERVICE {
        return Err(io::Error::other(
            "Use Windows Installer to remove the MSI installation of IdleOff",
        ));
    }
    let dir = install_path()?;
    match fs::symlink_metadata(&dir) {
        Ok(metadata) if metadata.is_dir() && metadata.file_attributes() & 0x400 == 0 => {}
        Ok(_) => {
            return Err(io::Error::other(
                "IdleOff installation directory is a reparse point or not a directory",
            ))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    match service::uninstall(LEGACY_SERVICE) {
        Ok(()) => {}
        Err(error) if error.raw_os_error() == Some(1060) => {}
        Err(error) => return Err(error),
    }
    let images: Vec<_> = BINARIES[1..].iter().map(|name| dir.join(name)).collect();
    process::terminate_images(&images)?;
    if !keep_settings {
        Key::remove(store::ROOT)?;
    }
    Key::remove(eventlog::SOURCE_KEY)?;
    let installed = dir.join(BINARIES[0]);
    let called_from_install = process::same_path(&env::current_exe()?, &installed);
    let mut deferred = false;
    for name in BINARIES {
        let file = dir.join(name);
        match fs::remove_file(&file) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error)
                if called_from_install
                    && file == installed
                    && matches!(error.raw_os_error(), Some(5 | 32)) =>
            {
                process::delete_after_reboot(&file)?;
                deferred = true;
            }
            Err(error) => return Err(error),
        }
    }
    if deferred {
        process::delete_after_reboot(&dir)?;
        println!("IdleOff removed. Windows will delete the running executable at the next reboot.");
    } else {
        match fs::remove_dir(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        println!("IdleOff removed.");
    }
    Ok(())
}
