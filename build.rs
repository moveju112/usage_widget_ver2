use std::{env, fs, path::PathBuf, process::Command};

const ICON: &str = "src/windows/app.ico";

/// One Win32 .res entry with numeric type and name IDs.
fn resource(kind: u16, id: u16, data: &[u8]) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend((data.len() as u32).to_le_bytes());
    entry.extend(32u32.to_le_bytes());
    for word in [0xffff, kind, 0xffff, id, 0, 0, 0, 0, 0, 0, 0, 0] {
        entry.extend(word.to_le_bytes());
    }
    entry.extend(data);
    entry.resize(entry.len().next_multiple_of(4), 0);
    entry
}

/// Windows shows icon group 1 as the file icon, and the tray loads the same group.
fn icon_resources(ico: &[u8]) -> Vec<u8> {
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let mut group = ico[..6].to_vec();
    let mut res = resource(0, 0, &[]);
    for (id, entry) in (1..=count).zip(ico[6..].chunks_exact(16)) {
        let [size, offset] =
            [8, 12].map(|at| u32::from_le_bytes(entry[at..at + 4].try_into().unwrap()) as usize);
        group.extend(&entry[..12]);
        group.extend(id.to_le_bytes());
        res.extend(resource(3, id, &ico[offset..offset + size]));
    }
    res.extend(resource(14, 1, &group));
    res
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut linked = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("app.res");
    fs::write(&linked, icon_resources(&fs::read(ICON).unwrap())).unwrap();
    // The MSVC linker takes .res files as they are; GNU ld needs an object file.
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        let windres = if cfg!(windows) {
            "windres".into()
        } else {
            format!(
                "{}-w64-mingw32-windres",
                env::var("CARGO_CFG_TARGET_ARCH").unwrap()
            )
        };
        let object = linked.with_extension("o");
        let status = Command::new(&windres)
            .args(["-J", "res", "-O", "coff"])
            .args([&linked, &object])
            .status()
            .unwrap_or_else(|err| panic!("{windres}: {err}"));
        assert!(status.success(), "{windres}: {status}");
        linked = object;
    }
    println!("cargo:rustc-link-arg-bins={}", linked.display());
}
