//! Opens the desktop app registered for a service's URI scheme (`claude`, `codex`).
//! The app itself is started, as the Start menu does, so no deep link has to be handled.

use super::{updates::share_foreground, wide, widget_log};
use serde_json::json;
use std::{io, path::Path, ptr::null};
use windows_sys::Win32::{
    System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    },
    UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
};

fn association(scheme: &str, kind: ASSOCSTR) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    let result = unsafe {
        AssocQueryStringW(
            ASSOCF_IS_PROTOCOL | ASSOCF_INIT_IGNOREUNKNOWN,
            kind,
            wide(scheme).as_ptr(),
            null(),
            buffer.as_mut_ptr(),
            &mut len,
        )
    };
    if result != 0 {
        return None;
    }
    let end = buffer.iter().position(|&c| c == 0)?;
    (end > 0).then(|| String::from_utf16_lossy(&buffer[..end]))
}

/// Launch targets, best first. Store packages only have an app ID; other installers only a file.
fn targets(scheme: &str) -> Vec<String> {
    let app = association(scheme, ASSOCSTR_APPID).map(|id| format!("shell:AppsFolder\\{id}"));
    // Windows answers with its own app picker when nothing handles the scheme.
    let file = association(scheme, ASSOCSTR_EXECUTABLE).filter(|file| {
        let path = Path::new(file);
        path.is_file()
            && !path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("OpenWith.exe"))
    });
    app.into_iter().chain(file).collect()
}

fn start(target: &str) -> io::Result<()> {
    let file = wide(target);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpFile: file.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    unsafe {
        let com = CoInitializeEx(
            null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        );
        let result = if ShellExecuteExW(&mut info) == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
        if com >= 0 {
            CoUninitialize();
        }
        result
    }
}

/// Returns whether an app was started, and logs what was tried.
pub(super) fn open(scheme: &str) -> bool {
    share_foreground();
    let mut tried = Vec::new();
    let opened = targets(scheme).into_iter().any(|target| {
        let result = start(&target);
        let error = result.as_ref().err().and_then(io::Error::raw_os_error);
        tried.push(json!({"target": target, "error": error}));
        result.is_ok()
    });
    widget_log(json!({"event": "launch", "service": scheme, "opened": opened, "tried": tried}));
    opened
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn reg(args: &[&str]) -> bool {
        Command::new("reg").args(args).status().unwrap().success()
    }

    #[test]
    fn finds_only_a_registered_app() {
        let scheme = format!("aut-test-{}", std::process::id());
        assert!(targets(&scheme).is_empty());
        let program = std::env::current_exe().unwrap();
        let command = format!("\"{}\" \"%1\"", program.display());
        // Wine resolves only machine-wide classes; Windows needs elevation to write those.
        let key = ["HKLM", "HKCU"]
            .map(|root| format!("{root}\\Software\\Classes\\{scheme}"))
            .into_iter()
            .find(|key| reg(&["add", key, "/v", "URL Protocol", "/d", "", "/f"]))
            .unwrap();
        let open = format!("{key}\\shell\\open\\command");
        let added = reg(&["add", &open, "/ve", "/d", &command, "/f"]);
        let found = targets(&scheme);
        assert!(reg(&["delete", &key, "/f"]) && added);
        assert!(
            found
                .last()
                .is_some_and(|file| file.eq_ignore_ascii_case(&program.to_string_lossy())),
            "{found:?}"
        );
    }
}
