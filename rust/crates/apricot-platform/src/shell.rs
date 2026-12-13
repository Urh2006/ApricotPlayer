//! Hands URLs, files and folders to the operating system: Explorer on
//! Windows, as the Windows UI does today, and `open` on macOS.

use std::{
    ffi::OsStr,
    io,
    path::Path,
    process::{Child, Command},
};

/// Opens a URL in the default browser.
///
/// # Errors
///
/// Returns the error of starting the system opener.
pub fn open_url(url: &str) -> io::Result<Child> {
    open(OsStr::new(url))
}

/// Opens a sign-in page in the default browser and waits until the
/// browser has it. On Windows this goes through the shell's own URL
/// handler, as the Spotify sign-in does: Explorer does not reliably pass a
/// long OAuth address with several query parameters on to the browser.
///
/// # Errors
///
/// Returns an error when no browser could be started.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn open_sign_in(url: &str) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            System::Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            },
            UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        },
        core::{PCWSTR, w},
    };
    let wide: Vec<u16> = OsStr::new(url).encode_wide().chain(Some(0)).collect();
    // SAFETY: ShellExecute wants COM on the calling thread, which may be a
    // worker; both strings are NUL-terminated and outlive the call, and
    // only a successful CoInitializeEx is balanced.
    let result = unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
        let result = ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
        if com {
            CoUninitialize();
        }
        result
    };
    // ShellExecuteW reports success with a value above 32.
    if result.0 as usize > 32 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Opens a sign-in page in the default browser and waits until the
/// browser has it.
///
/// # Errors
///
/// Returns an error when no browser could be started.
#[cfg(not(windows))]
pub fn open_sign_in(url: &str) -> io::Result<()> {
    open_url(url)?.wait().map(drop)
}

/// Opens a file with its default application, or a folder in the file
/// manager.
///
/// # Errors
///
/// Returns the error of starting the system opener.
pub fn open_path(path: &Path) -> io::Result<Child> {
    open(path.as_os_str())
}

#[cfg(windows)]
fn open(target: &OsStr) -> io::Result<Child> {
    Command::new("explorer.exe").arg(target).spawn()
}

#[cfg(target_os = "macos")]
fn open(target: &OsStr) -> io::Result<Child> {
    Command::new("/usr/bin/open").arg(target).spawn()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open(target: &OsStr) -> io::Result<Child> {
    Command::new("xdg-open").arg(target).spawn()
}
