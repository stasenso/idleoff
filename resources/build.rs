use std::{
    env, fs,
    path::{Path, PathBuf},
};

#[path = "icons/power.rs"]
mod art;

fn word(out: &mut Vec<u8>, value: u16) {
    out.extend(value.to_le_bytes());
}
fn dword(out: &mut Vec<u8>, value: u32) {
    out.extend(value.to_le_bytes());
}

fn record(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    dword(out, data.len() as u32);
    dword(out, 32);
    word(out, 0xffff);
    word(out, kind);
    word(out, 0xffff);
    word(out, id);
    dword(out, 0);
    word(out, if kind == 0 { 0 } else { 0x1030 });
    word(out, if kind == 11 { 0x0409 } else { 0 });
    dword(out, 0);
    dword(out, 0);
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn icon(out: &mut Vec<u8>) {
    let pixels = art::pixels(0x16814b, 0xffffff, false);
    let side = art::SIDE;
    let mut bitmap = Vec::new();
    dword(&mut bitmap, 40);
    dword(&mut bitmap, side as u32);
    dword(&mut bitmap, 2 * side as u32);
    word(&mut bitmap, 1);
    word(&mut bitmap, 32);
    bitmap.resize(40, 0);
    for row in pixels.chunks_exact(side).rev() {
        for &pixel in row {
            dword(&mut bitmap, pixel);
        }
    }
    for row in pixels.chunks_exact(side).rev() {
        for group in row.chunks_exact(8) {
            bitmap.push(
                group
                    .iter()
                    .fold(0, |mask, &pixel| (mask << 1) | u8::from(pixel == 0)),
            );
        }
    }
    record(out, 3, 1, &bitmap);
    let mut group = vec![0, 0, 1, 0, 1, 0, side as u8, side as u8, 0, 0];
    word(&mut group, 1);
    word(&mut group, 32);
    dword(&mut group, bitmap.len() as u32);
    word(&mut group, 1);
    record(out, 14, 1, &group);
}

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = Path::new("../../resources/manifests/idleoff.manifest");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rerun-if-changed=../../resources/icons/power.rs");
    let mut resource = Vec::new();
    record(&mut resource, 0, 0, &[]);
    let name = env::var("CARGO_PKG_NAME").unwrap();
    if name == "idleoff-service" {
        let mut message = Vec::new();
        let text = "%1\r\n\0".encode_utf16().collect::<Vec<_>>();
        dword(&mut message, 1);
        dword(&mut message, 0x1000);
        dword(&mut message, 0x1000);
        dword(&mut message, 16);
        word(
            &mut message,
            (4 + text.len() * 2).next_multiple_of(4) as u16,
        );
        word(&mut message, 1);
        for value in text {
            word(&mut message, value);
        }
        message.resize(message.len().next_multiple_of(4), 0);
        record(&mut resource, 11, 1, &message);
    } else {
        record(&mut resource, 24, 1, &fs::read(manifest).unwrap());
        icon(&mut resource);
    }
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("idleoff.res");
    fs::write(&path, resource).unwrap();
    println!("cargo:rustc-link-arg-bin={name}={}", path.display());
}
