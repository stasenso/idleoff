use crate::types::*;
use std::{cell::RefCell, io, mem, ptr};

#[path = "../../../resources/icons/power.rs"]
mod art;

const WM_CLOSE: u32 = 0x0010;
const WM_ENDSESSION: u32 = 0x0016;
const ENDSESSION_CLOSEAPP: isize = 0x0001;
const WM_DESTROY: u32 = 0x0002;
const WM_NCCREATE: u32 = 0x0081;
const WM_NCDESTROY: u32 = 0x0082;
const WM_COMMAND: u32 = 0x0111;
const WM_TIMER: u32 = 0x0113;
const WM_DPICHANGED: u32 = 0x02e0;
const WM_SETFONT: u32 = 0x0030;
const USER_DATA: i32 = -21;
const WINDOW_STYLE: u32 = 0x00c80000;
const WINDOW_EX_STYLE: u32 = 0x00010080;
const TRAY_MESSAGE: u32 = 0x8001;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct Message {
    window: Raw,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    point: Point,
    private: u32,
}

#[repr(C)]
struct WindowClass {
    size: u32,
    style: u32,
    callback: unsafe extern "system" fn(Raw, u32, usize, isize) -> isize,
    class_extra: i32,
    window_extra: i32,
    instance: Raw,
    icon: Raw,
    cursor: Raw,
    brush: Raw,
    menu: *const u16,
    name: *const u16,
    small_icon: Raw,
}

#[repr(C)]
struct Creation {
    param: Raw,
    instance: Raw,
    menu: Raw,
    parent: Raw,
    cy: i32,
    cx: i32,
    y: i32,
    x: i32,
    style: i32,
    name: *const u16,
    class: *const u16,
    extended: u32,
}

#[repr(C)]
struct NotifyData {
    size: u32,
    window: Raw,
    id: u32,
    flags: u32,
    message: u32,
    icon: Raw,
    tip: [u16; 128],
    state: u32,
    mask: u32,
    info: [u16; 256],
    version: u32,
    title: [u16; 64],
    info_flags: u32,
    guid: [u8; 16],
    balloon: Raw,
}

#[repr(C)]
struct BitmapInfo {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    image_size: u32,
    x: i32,
    y: i32,
    used: u32,
    important: u32,
    color: u32,
}

#[repr(C)]
struct IconInfo {
    icon: i32,
    x: u32,
    y: u32,
    mask: Raw,
    color: Raw,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(module: *const u16) -> Raw;
    fn GetProcAddress(module: Raw, name: *const u8) -> Raw;
    fn SetLastError(code: u32);
    fn CreateMutexExW(
        attributes: *const Attributes,
        name: *const u16,
        flags: u32,
        access: u32,
    ) -> Raw;
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassExW(class: *const WindowClass) -> u16;
    fn UnregisterClassW(class: *const u16, instance: Raw) -> i32;
    fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Raw,
        menu: Raw,
        instance: Raw,
        param: Raw,
    ) -> Raw;
    fn DefWindowProcW(window: Raw, message: u32, wparam: usize, lparam: isize) -> isize;
    fn SetWindowLongPtrW(window: Raw, index: i32, value: isize) -> isize;
    fn GetWindowLongPtrW(window: Raw, index: i32) -> isize;
    fn GetMessageW(message: *mut Message, window: Raw, min: u32, max: u32) -> i32;
    fn TranslateMessage(message: *const Message) -> i32;
    fn DispatchMessageW(message: *const Message) -> isize;
    fn IsDialogMessageW(window: Raw, message: *mut Message) -> i32;
    fn PostQuitMessage(code: i32);
    fn DestroyWindow(window: Raw) -> i32;
    fn IsWindow(window: Raw) -> i32;
    fn IsWindowVisible(window: Raw) -> i32;
    fn LoadCursorW(instance: Raw, cursor: *const u16) -> Raw;
    fn LoadIconW(instance: Raw, icon: *const u16) -> Raw;
    fn SetTimer(window: Raw, event: usize, interval: u32, callback: Raw) -> usize;
    fn SetWindowTextW(window: Raw, text: *const u16) -> i32;
    fn GetWindowTextW(window: Raw, text: *mut u16, max: i32) -> i32;
    fn SetWindowPos(
        window: Raw,
        after: Raw,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> i32;
    fn AdjustWindowRectEx(rect: *mut Rect, style: u32, menu: i32, ex: u32) -> i32;
    fn GetDC(window: Raw) -> Raw;
    fn ReleaseDC(window: Raw, dc: Raw) -> i32;
    fn ShowWindow(window: Raw, show: i32) -> i32;
    fn SetForegroundWindow(window: Raw) -> i32;
    fn SetFocus(window: Raw) -> Raw;
    fn SendMessageW(window: Raw, message: u32, wparam: usize, lparam: isize) -> isize;
    fn PostMessageW(window: Raw, message: u32, wparam: usize, lparam: isize) -> i32;
    fn MessageBoxW(window: Raw, text: *const u16, title: *const u16, style: u32) -> i32;
    fn CreatePopupMenu() -> Raw;
    fn AppendMenuW(menu: Raw, flags: u32, id: usize, title: *const u16) -> i32;
    fn DestroyMenu(menu: Raw) -> i32;
    fn TrackPopupMenuEx(menu: Raw, flags: u32, x: i32, y: i32, window: Raw, params: Raw) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn RegisterWindowMessageW(name: *const u16) -> u32;
    fn CreateIconIndirect(info: *const IconInfo) -> Raw;
    fn DestroyIcon(icon: Raw) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike: u32,
        charset: u32,
        output: u32,
        clip: u32,
        quality: u32,
        pitch: u32,
        face: *const u16,
    ) -> Raw;
    fn DeleteObject(object: Raw) -> i32;
    fn GetDeviceCaps(dc: Raw, index: i32) -> i32;
    fn CreateDIBSection(
        dc: Raw,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut Raw,
        section: Raw,
        offset: u32,
    ) -> Raw;
    fn CreateBitmap(
        width: i32,
        height: i32,
        planes: u32,
        bits_per_pixel: u32,
        bits: *const u8,
    ) -> Raw;
}

#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(message: u32, data: *mut NotifyData) -> i32;
}

#[derive(Clone, Copy)]
pub struct Window(Raw);

#[derive(Clone, Copy)]
pub enum Event {
    Init,
    Tick,
    Command(u16),
    Close,
    EndSession,
    Destroy,
    Dpi { x: i32, y: i32 },
    TrayMenu { x: i32, y: i32 },
    Custom(u32),
}

pub trait App {
    fn event(&mut self, window: Window, event: Event) -> io::Result<()>;
}

struct Context<'a> {
    app: RefCell<&'a mut dyn App>,
    error: RefCell<Option<io::Error>>,
}

unsafe extern "system" fn window_proc(
    raw: Raw,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    if message == WM_NCCREATE {
        let create = unsafe { &*(lparam as *const Creation) };
        unsafe { SetWindowLongPtrW(raw, USER_DATA, create.param as isize) };
    }
    let context = unsafe { GetWindowLongPtrW(raw, USER_DATA) } as *const Context<'_>;
    if message == WM_NCDESTROY {
        unsafe { SetWindowLongPtrW(raw, USER_DATA, 0) };
    }
    let event = match message {
        WM_TIMER => Some(Event::Tick),
        WM_COMMAND if lparam == 0 || (wparam >> 16) == 0 => Some(Event::Command(wparam as u16)),
        WM_CLOSE => Some(Event::Close),
        WM_ENDSESSION if wparam != 0 && lparam & ENDSESSION_CLOSEAPP != 0 => {
            Some(Event::EndSession)
        }
        WM_DESTROY => Some(Event::Destroy),
        WM_DPICHANGED if lparam != 0 => {
            let rect = unsafe { &*(lparam as *const Rect) };
            Some(Event::Dpi {
                x: rect.left,
                y: rect.top,
            })
        }
        TRAY_MESSAGE if matches!(lparam as u16, 0x202 | 0x205 | 0x007b | 0x0401) => {
            Some(Event::TrayMenu {
                x: wparam as i16 as i32,
                y: (wparam >> 16) as i16 as i32,
            })
        }
        0xc000..=0xffff => Some(Event::Custom(message)),
        _ => None,
    };
    if let Some(event) = event {
        if !context.is_null() {
            let context = unsafe { &*context };
            if let Ok(mut app) = context.app.try_borrow_mut() {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    app.event(Window(raw), event)
                }))
                .unwrap_or_else(|_| Err(io::Error::other("window event panicked")));
                if let Err(error) = result {
                    let mut previous = context.error.borrow_mut();
                    if previous.is_none() {
                        *previous = Some(error);
                    }
                    unsafe { PostQuitMessage(1) };
                }
            }
        }
        if message == WM_DESTROY {
            unsafe { PostQuitMessage(0) };
        }
        return 0;
    }
    unsafe { DefWindowProcW(raw, message, wparam, lparam) }
}

struct Class {
    name: Vec<u16>,
    instance: Raw,
}

impl Drop for Class {
    fn drop(&mut self) {
        unsafe { UnregisterClassW(self.name.as_ptr(), self.instance) };
    }
}

pub fn run(class: &str, title: &str, app: &mut dyn App) -> io::Result<()> {
    let instance = unsafe { GetModuleHandleW(ptr::null()) };
    let class = Class {
        name: wide(class),
        instance,
    };
    let definition = WindowClass {
        size: mem::size_of::<WindowClass>() as u32,
        style: 0,
        callback: window_proc,
        class_extra: 0,
        window_extra: 0,
        instance,
        icon: unsafe { LoadIconW(instance, ptr::without_provenance(1)) },
        cursor: unsafe { LoadCursorW(ptr::null_mut(), 32512 as *const u16) },
        brush: 16 as Raw,
        menu: ptr::null(),
        name: class.name.as_ptr(),
        small_icon: ptr::null_mut(),
    };
    if unsafe { RegisterClassExW(&definition) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let context = Context {
        app: RefCell::new(app),
        error: RefCell::new(None),
    };
    let raw = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE,
            class.name.as_ptr(),
            wide(title).as_ptr(),
            WINDOW_STYLE,
            i32::MIN,
            i32::MIN,
            480,
            380,
            ptr::null_mut(),
            ptr::null_mut(),
            instance,
            (&context as *const Context<'_>).cast_mut().cast(),
        )
    };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let window = Window(raw);
    let init = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        context.app.borrow_mut().event(window, Event::Init)
    }))
    .unwrap_or_else(|_| Err(io::Error::other("window initialization panicked")));
    let result = init.and_then(|_| {
        let mut message: Message = unsafe { mem::zeroed() };
        loop {
            match unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) } {
                0 => return Ok(()),
                -1 => return Err(io::Error::last_os_error()),
                _ => {}
            }
            if !window.visible() || unsafe { IsDialogMessageW(raw, &mut message) } == 0 {
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
    });
    if unsafe { IsWindow(raw) } != 0 {
        if let Err(error) = check(unsafe { DestroyWindow(raw) }) {
            unsafe { SetWindowLongPtrW(raw, USER_DATA, 0) };
            return Err(error);
        }
    }
    match context.error.into_inner() {
        None => result,
        Some(error) => Err(error),
    }
}

pub struct Instance {
    _mutex: Handle,
}
pub fn single_instance(name: &str) -> io::Result<Option<Instance>> {
    unsafe { SetLastError(0) };
    let handle = unsafe { CreateMutexExW(ptr::null(), wide(name).as_ptr(), 0, 0x100000) };
    let error = error_code();
    let mutex = Handle::new(handle)?;
    Ok((error != 183).then_some(Instance { _mutex: mutex }))
}

pub fn registered_message(name: &str) -> io::Result<u32> {
    let message = unsafe { RegisterWindowMessageW(wide(name).as_ptr()) };
    if message == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(message)
    }
}

pub fn show_error(text: &str) {
    Window(ptr::null_mut()).message("IdleOff", text, true);
}

impl Window {
    pub fn timer(self, interval: u32) -> io::Result<()> {
        if unsafe { SetTimer(self.0, 1, interval, ptr::null_mut()) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn dpi(self) -> u32 {
        type QueryDpi = unsafe extern "system" fn(Raw) -> u32;
        let module = unsafe { GetModuleHandleW(wide("user32.dll").as_ptr()) };
        let address = unsafe { GetProcAddress(module, c"GetDpiForWindow".as_ptr().cast()) };
        if !address.is_null() {
            let dpi = unsafe { mem::transmute::<Raw, QueryDpi>(address)(self.0) };
            if dpi != 0 {
                return dpi;
            }
        }
        let dc = unsafe { GetDC(self.0) };
        if dc.is_null() {
            return 96;
        }
        let dpi = unsafe { GetDeviceCaps(dc, 88) };
        unsafe { ReleaseDC(self.0, dc) };
        u32::try_from(dpi)
            .ok()
            .filter(|&dpi| dpi != 0)
            .unwrap_or(96)
    }

    pub fn resize(self, width: i32, height: i32, at: Option<(i32, i32)>) -> io::Result<()> {
        type Adjust = unsafe extern "system" fn(*mut Rect, u32, i32, u32, u32) -> i32;
        let dpi = self.dpi();
        let mut rect = Rect {
            left: 0,
            top: 0,
            right: scaled(width, dpi),
            bottom: scaled(height, dpi),
        };
        let module = unsafe { GetModuleHandleW(wide("user32.dll").as_ptr()) };
        let adjust = unsafe { GetProcAddress(module, c"AdjustWindowRectExForDpi".as_ptr().cast()) };
        check(unsafe {
            if adjust.is_null() {
                AdjustWindowRectEx(&mut rect, WINDOW_STYLE, 0, WINDOW_EX_STYLE)
            } else {
                mem::transmute::<Raw, Adjust>(adjust)(
                    &mut rect,
                    WINDOW_STYLE,
                    0,
                    WINDOW_EX_STYLE,
                    dpi,
                )
            }
        })?;
        let (x, y) = at.unwrap_or_default();
        self.position(
            x,
            y,
            rect.right - rect.left,
            rect.bottom - rect.top,
            0x14 | if at.is_none() { 2 } else { 0 },
        )
    }

    fn position(self, x: i32, y: i32, w: i32, h: i32, flags: u32) -> io::Result<()> {
        check(unsafe { SetWindowPos(self.0, ptr::null_mut(), x, y, w, h, flags) })
    }

    pub fn visible(self) -> bool {
        unsafe { IsWindowVisible(self.0) != 0 }
    }
    pub fn hide(self) {
        unsafe { ShowWindow(self.0, 0) };
    }
    pub fn show(self, activate: bool) {
        unsafe {
            ShowWindow(self.0, if activate { 5 } else { 4 });
        }
        if activate {
            unsafe { SetForegroundWindow(self.0) };
        }
    }

    pub fn topmost(self) -> io::Result<()> {
        check(unsafe { SetWindowPos(self.0, -1isize as Raw, 0, 0, 0, 0, 0x13) })
    }

    pub fn quit(self) {
        unsafe { PostQuitMessage(0) };
    }

    pub fn message(self, title: &str, text: &str, error: bool) {
        unsafe {
            MessageBoxW(
                self.0,
                wide(text).as_ptr(),
                wide(title).as_ptr(),
                if error { 0x10 } else { 0x40 },
            );
        }
    }

    pub fn confirm(self, title: &str, text: &str) -> bool {
        // Yes/No, with No as the default button.
        (unsafe { MessageBoxW(self.0, wide(text).as_ptr(), wide(title).as_ptr(), 0x10124) }) == 6
    }

    pub fn install_msi(self, path: &std::path::Path) -> io::Result<()> {
        crate::msi::install(self.0, path)
    }

    pub fn control(self, kind: ControlType, text: &str, id: u16) -> io::Result<Control> {
        let (class, extra, style) = match kind {
            ControlType::Label => ("STATIC", 0, 0),
            ControlType::Edit => ("EDIT", 0x200, 0x10000 | 0x80),
            ControlType::Check => ("BUTTON", 0, 0x10000 | 3),
            ControlType::Button => ("BUTTON", 0, 0x10000),
            ControlType::DefaultButton => ("BUTTON", 0, 0x10000 | 1),
        };
        let raw = unsafe {
            CreateWindowExW(
                extra,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                0x50000000 | style,
                0,
                0,
                0,
                0,
                self.0,
                usize::from(id) as Raw,
                GetModuleHandleW(ptr::null()),
                ptr::null_mut(),
            )
        };
        if raw.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Control(Window(raw)))
        }
    }
}

fn scaled(n: i32, dpi: u32) -> i32 {
    (n * dpi as i32 + 48) / 96
}

pub enum ControlType {
    Label,
    Edit,
    Check,
    Button,
    DefaultButton,
}

#[derive(Clone, Copy)]
pub struct Control(Window);

impl Control {
    pub fn layout(self, font: &Font, x: i32, y: i32, width: i32, height: i32) -> io::Result<()> {
        self.0.position(
            scaled(x, font.dpi),
            scaled(y, font.dpi),
            scaled(width, font.dpi),
            scaled(height, font.dpi),
            0x14,
        )?;
        unsafe { SendMessageW(self.0 .0, WM_SETFONT, font.handle.0 as usize, 1) };
        Ok(())
    }

    pub fn set_text(self, text: &str) -> io::Result<()> {
        check(unsafe { SetWindowTextW(self.0 .0, wide(text).as_ptr()) })
    }

    pub fn text(self) -> String {
        let mut text = [0u16; 128];
        let count = unsafe { GetWindowTextW(self.0 .0, text.as_mut_ptr(), text.len() as i32) };
        String::from_utf16_lossy(&text[..count as usize])
    }

    pub fn set_checked(self, checked: bool) {
        unsafe { SendMessageW(self.0 .0, 0x00f1, checked.into(), 0) };
    }

    pub fn checked(self) -> bool {
        unsafe { SendMessageW(self.0 .0, 0x00f0, 0, 0) == 1 }
    }

    pub fn focus(self) {
        unsafe { SetFocus(self.0 .0) };
    }
}

struct Gdi(Raw);

impl Gdi {
    fn new(raw: Raw) -> io::Result<Self> {
        if raw.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Gdi {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.0) };
    }
}

pub struct Font {
    handle: Gdi,
    dpi: u32,
}
impl Font {
    pub fn new(window: Window) -> io::Result<Self> {
        let dpi = window.dpi();
        let font = unsafe {
            CreateFontW(
                -scaled(15, dpi),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                wide("Segoe UI").as_ptr(),
            )
        };
        Ok(Self {
            handle: Gdi::new(font)?,
            dpi,
        })
    }
}

pub struct Menu(Raw);

impl Menu {
    pub fn new() -> io::Result<Self> {
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(menu))
        }
    }

    pub fn item(&self, id: u16, text: &str, enabled: bool, checked: bool) -> io::Result<()> {
        let flags = (if enabled { 0 } else { 1 }) | (if checked { 8 } else { 0 });
        check(unsafe { AppendMenuW(self.0, flags, usize::from(id), wide(text).as_ptr()) })
    }

    pub fn separator(&self) -> io::Result<()> {
        check(unsafe { AppendMenuW(self.0, 0x0800, 0, ptr::null()) })
    }

    pub fn show(&self, window: Window, x: i32, y: i32) -> io::Result<u16> {
        let mut at = Point { x, y };
        if (x, y) == (-1, -1) || (x, y) == (0, 0) {
            check(unsafe { GetCursorPos(&mut at) })?;
        }
        unsafe { SetForegroundWindow(window.0) };
        let chosen =
            unsafe { TrackPopupMenuEx(self.0, 0x0182, at.x, at.y, window.0, ptr::null_mut()) };
        check(unsafe { PostMessageW(window.0, 0, 0, 0) })?;
        Ok(chosen as u16)
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe { DestroyMenu(self.0) };
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum IconColor {
    Green,
    Gray,
    Yellow,
    Red,
    Disconnected,
}

struct Icon(Raw);
impl Icon {
    fn new(color: IconColor) -> io::Result<Self> {
        let (color, ink, crossed) = match color {
            IconColor::Green => (0x16814b, 0xffffff, false),
            IconColor::Gray => (0x646d78, 0xffffff, false),
            IconColor::Yellow => (0xf0bb34, 0x272018, false),
            IconColor::Red => (0xc3323b, 0xffffff, false),
            IconColor::Disconnected => (0x646d78, 0xffffff, true),
        };
        let pixels = art::pixels(color, ink, crossed);
        let side = art::SIDE as i32;
        let bitmap = BitmapInfo {
            size: 40,
            width: side,
            height: -side,
            planes: 1,
            bits: 32,
            compression: 0,
            image_size: 0,
            x: 0,
            y: 0,
            used: 0,
            important: 0,
            color: 0,
        };
        let mut bits = ptr::null_mut();
        let dib = Gdi::new(unsafe {
            CreateDIBSection(ptr::null_mut(), &bitmap, 0, &mut bits, ptr::null_mut(), 0)
        })?;
        if bits.is_null() {
            return Err(io::Error::other("missing icon bitmap buffer"));
        }
        unsafe { ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast(), pixels.len()) };
        let mut mask = [0u8; art::SIDE * art::SIDE / 8];
        for (i, pixel) in pixels.iter().enumerate() {
            if *pixel == 0 {
                mask[i / 8] |= 0x80 >> (i % 8);
            }
        }
        let mask = Gdi::new(unsafe { CreateBitmap(side, side, 1, 1, mask.as_ptr()) })?;
        let info = IconInfo {
            icon: 1,
            x: 0,
            y: 0,
            mask: mask.0,
            color: dib.0,
        };
        let raw = unsafe { CreateIconIndirect(&info) };
        if raw.is_null() {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.0) };
    }
}

pub struct TrayIcon {
    window: Window,
    icon: Icon,
    color: IconColor,
}

impl TrayIcon {
    pub fn add(window: Window, color: IconColor, tip: &str) -> io::Result<Self> {
        let icon = Icon::new(color)?;
        let mut data = notify_data(window, &icon, tip);
        check(unsafe { Shell_NotifyIconW(0, &mut data) })?;
        data.version = 4;
        if let Err(error) = check(unsafe { Shell_NotifyIconW(4, &mut data) }) {
            unsafe { Shell_NotifyIconW(2, &mut data) };
            return Err(error);
        }
        Ok(Self {
            window,
            icon,
            color,
        })
    }

    pub fn update(&mut self, color: IconColor, tip: &str) -> io::Result<()> {
        let next = if color != self.color {
            Some(Icon::new(color)?)
        } else {
            None
        };
        let mut data = notify_data(self.window, next.as_ref().unwrap_or(&self.icon), tip);
        check(unsafe { Shell_NotifyIconW(1, &mut data) })?;
        if let Some(icon) = next {
            self.icon = icon;
        }
        self.color = color;
        Ok(())
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        let mut data = notify_data(self.window, &self.icon, "");
        unsafe { Shell_NotifyIconW(2, &mut data) };
    }
}

fn notify_data(window: Window, icon: &Icon, tip: &str) -> NotifyData {
    let mut data: NotifyData = unsafe { mem::zeroed() };
    data.size = mem::size_of::<NotifyData>() as u32;
    data.window = window.0;
    data.id = 1;
    data.flags = 1 | 2 | 4 | 0x80;
    data.message = TRAY_MESSAGE;
    data.icon = icon.0;
    for (slot, value) in data.tip[..127].iter_mut().zip(tip.encode_utf16()) {
        *slot = value;
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_window_dispatches_timer_and_creates_native_resources() -> io::Result<()> {
        struct Probe(bool);
        impl App for Probe {
            fn event(&mut self, window: Window, event: Event) -> io::Result<()> {
                match event {
                    Event::Init => {
                        assert!(!window.visible());
                        assert!(window.dpi() > 0);
                        let _icon = Icon::new(IconColor::Disconnected)?;
                        let _menu = Menu::new()?;
                        let control = window.control(ControlType::Edit, "30", 1)?;
                        assert_eq!(control.text(), "30");
                        window.timer(10)?;
                    }
                    Event::Tick => {
                        self.0 = true;
                        window.quit();
                    }
                    _ => {}
                }
                Ok(())
            }
        }
        let mut probe = Probe(false);
        run("IdleOff.GuiTest", "IdleOff test", &mut probe)?;
        assert!(probe.0);
        Ok(())
    }
}
