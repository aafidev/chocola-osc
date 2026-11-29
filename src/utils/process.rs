// src/utils/process.rs
use windows::{
    Win32::{
        Foundation::{BOOL, HWND, LPARAM},
        System::{
            ProcessStatus::K32GetModuleBaseNameA,
            Threading::{OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_VM_READ},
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

        let h_process = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid);
        if let Ok(process) = h_process {
            let mut name_buf = [0u8; 260];
            if K32GetModuleBaseNameA(process, None, &mut name_buf) > 0 {
                let name = String::from_utf8_lossy(&name_buf)
                    .trim_end_matches(char::from(0))
                    .to_string();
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
