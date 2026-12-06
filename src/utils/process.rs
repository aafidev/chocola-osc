// src/utils/process.rs
use windows::{
    Win32::{
        Foundation::{CloseHandle, BOOL, HWND, LPARAM},
        System::{
            ProcessStatus::K32GetProcessImageFileNameA,
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
        UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible},
    },
};

pub fn get_running_apps() -> Vec<String> {
    let mut apps = Vec::new();

    unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let app_list = &mut *(lparam.0 as *mut Vec<String>);
        if !IsWindowVisible(hwnd).as_bool() {
            return true.into();
        }

        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return true.into();
        }

        // Least privilege: the image path needs only limited query rights,
        // not read access to the other process's memory.
        if let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let mut path_buf = [0u8; 1024];
            let len = K32GetProcessImageFileNameA(process, &mut path_buf) as usize;
            let _ = CloseHandle(process);
            if len > 0 {
                let path = String::from_utf8_lossy(&path_buf[..len]);
                let name = path.rsplit('\\').next().unwrap_or(&path).to_string();
                if !app_list.contains(&name) {
                    app_list.push(name);
                }
            }
        }

        true.into()
    }

    unsafe {
        let lparam = LPARAM(&mut apps as *mut _ as isize);
        let _ = EnumWindows(Some(enum_windows_proc), lparam);
    }

    apps.sort();
    apps.dedup();
    apps
}
