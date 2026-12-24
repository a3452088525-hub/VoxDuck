use serde::Serialize;
use std::ffi::c_void;
use windows::core::w;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWINDOWATTRIBUTE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, GetWindowRect, SM_CXSCREEN, SM_CYSCREEN,
};

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SystemTheme {
    pub is_dark: bool,
    pub accent_hex: String,
    pub accent_r: u8,
    pub accent_g: u8,
    pub accent_b: u8,
}

fn read_reg_dword(subkey: windows::core::PCWSTR, value: windows::core::PCWSTR) -> Option<u32> {
    let mut data: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            value,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    if status.is_ok() {
        Some(data)
    } else {
        None
    }
}

/// Read current Windows light/dark preference and DWM Accent Color.
pub fn read_system_theme() -> SystemTheme {
    let is_light = read_reg_dword(
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
        w!("AppsUseLightTheme"),
    )
    .map(|v| v != 0)
    .unwrap_or(false);

    // DWM AccentColor is stored as ABGR (0xAABBGGRR)
    let (r, g, b) = if let Some(abgr) = read_reg_dword(
        w!("Software\\Microsoft\\Windows\\DWM"),
        w!("AccentColor"),
    ) {
        (
            (abgr & 0xFF) as u8,
            ((abgr >> 8) & 0xFF) as u8,
            ((abgr >> 16) & 0xFF) as u8,
        )
    } else if let Some(argb) = read_reg_dword(
        w!("Software\\Microsoft\\Windows\\DWM"),
        w!("ColorizationColor"),
    ) {
        (
            ((argb >> 16) & 0xFF) as u8,
            ((argb >> 8) & 0xFF) as u8,
            (argb & 0xFF) as u8,
        )
    } else {
        (56, 189, 248)
    };

    SystemTheme {
        is_dark: !is_light,
        accent_hex: format!("#{r:02x}{g:02x}{b:02x}"),
        accent_r: r,
        accent_g: g,
        accent_b: b,
    }
}

/// Apply Windows 11 native Acrylic liquid glass backdrop + rounded corners to a window HWND.
pub fn apply_win11_glass(hwnd_raw: isize, is_dark: bool, enable_acrylic: bool) {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    unsafe {
        // Rounded window corners on Win11
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const c_void,
            std::mem::size_of_val(&corner) as u32,
        );

        // Sync dark/light DWM frame mode
        let dark_val: i32 = if is_dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const _ as *const c_void,
            std::mem::size_of_val(&dark_val) as u32,
        );

        // DWMWA_SYSTEMBACKDROP_TYPE = 38
        // 3 = DWMSBT_TRANSIENTWINDOW (Acrylic - strongest frosted glass blur)
        // 2 = DWMSBT_MAINWINDOW (Mica)
        // 1 = DWMSBT_NONE
        let backdrop_type: i32 = if enable_acrylic { 3 } else { 2 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(38),
            &backdrop_type as *const _ as *const c_void,
            std::mem::size_of_val(&backdrop_type) as u32,
        );
    }
}

pub fn get_cursor_pos() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_ok() {
            Some((pt.x, pt.y))
        } else {
            None
        }
    }
}

pub fn get_primary_screen_size() -> (i32, i32) {
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

pub fn get_window_rect_raw(hwnd_raw: isize) -> Option<(i32, i32, i32, i32)> {
    let hwnd = HWND(hwnd_raw as *mut c_void);
    let mut r = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut r).is_ok() {
            Some((r.left, r.top, r.right, r.bottom))
        } else {
            None
        }
    }
}
