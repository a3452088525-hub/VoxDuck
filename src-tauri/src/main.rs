#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
};

fn install_panic_logger() {
    std::panic::set_hook(Box::new(|info| {
        if let Some(dir) = dirs::config_dir() {
            let log_dir = dir.join("VoxDuck");
            let _ = std::fs::create_dir_all(&log_dir);
            let msg = format!("[panic] {info}\n");
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(log_dir.join("crash.log"))
                .and_then(|mut f| std::io::Write::write_all(&mut f, msg.as_bytes()));
        }
    }));
}

fn main() {
    install_panic_logger();
    // Strictly enforce a single running VoxDuck instance across the user session
    let mutex = unsafe { CreateMutexW(None, false, w!("Local\\VoxDuck_SingleInstance_Mutex_v1")) };
    if let Ok(handle) = mutex {
        let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if already_running {
            unsafe {
                if let Ok(hwnd) = FindWindowW(None, w!("VoxDuck")) {
                    if !hwnd.0.is_null() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                        let _ = SetForegroundWindow(hwnd);
                    }
                }
                let _ = CloseHandle(handle);
            }
            return;
        }
        // Keep handle alive for the lifetime of the process
        voxduck_lib::run();
        unsafe {
            let _ = CloseHandle(handle);
        }
        return;
    }

    voxduck_lib::run();
}
