//! Single-instance guard and bringing Chocola's main window to the front.

use windows::core::{w, PWSTR};
use windows::Win32::Foundation::{CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, HWND, LPARAM};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow,
    SW_RESTORE, SW_SHOW,
};

/// True if another Chocola is already running (this one should hand over
/// and exit). Holds a named mutex for the life of the process.
/// `CHOCOLA_MULTI=1` skips the check (side-by-side test builds).
pub fn another_instance_running() -> bool {
    if std::env::var_os("CHOCOLA_MULTI").is_some() {
        return false;
    }
    unsafe {
        match CreateMutexW(None, true, w!("Local\\Chocola.SingleInstance")) {
            // Leak the handle: the mutex must live until the process exits.
            Ok(_handle) => GetLastError() == ERROR_ALREADY_EXISTS,
            Err(_) => false,
        }
    }
}

struct Search {
    /// Some(pid): only that process's window. None: any other Chocola.exe.
    pid: Option<u32>,
    own_pid: u32,
    found: Option<HWND>,
}

/// Full path of a process's executable.
pub fn exe_name(pid: u32) -> Option<String> {
    unsafe { exe_name_inner(pid) }
}

unsafe fn exe_name_inner(pid: u32) -> Option<String> {
    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    let mut buf = [0u16; 520];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
    let _ = CloseHandle(h);
    ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let s = &mut *(lparam.0 as *mut Search);
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    let mut title = [0u16; 64];
    let n = GetWindowTextW(hwnd, &mut title);
    if String::from_utf16_lossy(&title[..n.max(0) as usize]) != "Chocola" {
        return true.into();
    }
    let matches = match s.pid {
        Some(p) => pid == p,
        None => {
            pid != s.own_pid
                && exe_name(pid).map_or(false, |e| e.to_lowercase().rsplit(['\\', '/']).next().map_or(false, |f| f.starts_with("chocola")))
        }
    };
    if matches {
        s.found = Some(hwnd);
        return false.into();
    }
    true.into()
}

unsafe fn find(pid: Option<u32>) -> Option<HWND> {
    let mut s = Search { pid, own_pid: GetCurrentProcessId(), found: None };
    let _ = EnumWindows(Some(enum_cb), LPARAM(&mut s as *mut Search as isize));
    s.found
}

unsafe fn raise(hwnd: HWND) {
    if IsIconic(hwnd).as_bool() {
        let _ = ShowWindow(hwnd, SW_RESTORE);
    } else if !IsWindowVisible(hwnd).as_bool() {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    let _ = SetForegroundWindow(hwnd);
}

/// Bring the already-running Chocola to the front (from a second launch).
pub fn focus_other_instance() {
    unsafe {
        if let Some(h) = find(None) {
            raise(h);
        }
    }
}

/// Restore and focus this process's main window (works while minimised,
/// when egui can't process viewport commands for it).
pub fn focus_main_window() {
    unsafe {
        if let Some(h) = find(Some(GetCurrentProcessId())) {
            raise(h);
        }
    }
}
