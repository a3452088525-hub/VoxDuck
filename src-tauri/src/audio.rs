use serde::Serialize;
use std::collections::BTreeMap;
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::{CloseHandle, BOOL};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{
    eCapture, eRender, AudioSessionStateActive, AudioSessionStateInactive, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};

#[derive(Debug, Clone, Serialize)]
pub struct CaptureSessionInfo {
    pub process_name: String,
    pub display_name: String,
    pub pid: u32,
    pub ignored: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlaybackAppInfo {
    pub process_name: String,
    pub display_name: String,
    pub pids: Vec<u32>,
    pub volume: f32,
    pub muted: bool,
    pub active: bool,
    pub peak: f32,
}

pub fn ensure_com_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

pub fn get_process_exe_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        let name = full
            .rsplit(|c| c == '\\' || c == '/')
            .next()
            .unwrap_or(&full)
            .to_string();
        if name.is_empty() {
            None
        } else {
            Some(name)
        }
    }
}

pub fn friendly_app_label(exe_name: &str) -> String {
    match exe_name.to_ascii_lowercase().as_str() {
        "oopz.exe" => "Oopz".into(),
        "kook.exe" => "KOOK".into(),
        "discord.exe" => "Discord".into(),
        "wechat.exe" | "weixin.exe" => "微信".into(),
        "qq.exe" => "QQ".into(),
        "wemeetapp.exe" => "腾讯会议".into(),
        "teams.exe" | "ms-teams.exe" => "Microsoft Teams".into(),
        "zoom.exe" => "Zoom".into(),
        "cloudmusic.exe" => "网易云音乐".into(),
        "qqmusic.exe" => "QQ音乐".into(),
        "spotify.exe" => "Spotify".into(),
        "msedge.exe" => "Microsoft Edge".into(),
        "chrome.exe" => "Google Chrome".into(),
        "firefox.exe" => "Firefox".into(),
        "potplayermini64.exe" | "potplayermini.exe" => "PotPlayer".into(),
        "vlc.exe" => "VLC".into(),
        "mixline.exe" => "MIXLINE".into(),
        "obs64.exe" | "obs32.exe" => "OBS Studio".into(),
        _ => {
            let trimmed = exe_name
                .strip_suffix(".exe")
                .or_else(|| exe_name.strip_suffix(".EXE"))
                .unwrap_or(exe_name);
            trimmed.to_string()
        }
    }
}

/// Enumerate all active capture (microphone) sessions across all active capture endpoints.
pub fn scan_active_capture_sessions(ignored_list: &[String]) -> Vec<CaptureSessionInfo> {
    ensure_com_init();
    let self_pid = std::process::id();
    let mut found: BTreeMap<String, CaptureSessionInfo> = BTreeMap::new();

    unsafe {
        let enumerator: IMMDeviceEnumerator =
            match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                Ok(e) => e,
                Err(_) => return vec![],
            };
        let collection = match enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) {
            Ok(c) => c,
            Err(_) => return vec![],
        };
        let dev_count = collection.GetCount().unwrap_or(0);

        for i in 0..dev_count {
            let Ok(device) = collection.Item(i) else {
                continue;
            };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(session_enum) = manager.GetSessionEnumerator() else {
                continue;
            };
            let sess_count = session_enum.GetCount().unwrap_or(0);

            for j in 0..sess_count {
                let Ok(ctl) = session_enum.GetSession(j) else {
                    continue;
                };
                let state = ctl.GetState().unwrap_or(AudioSessionStateInactive);
                if state != AudioSessionStateActive {
                    continue;
                }
                let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let pid = ctl2.GetProcessId().unwrap_or(0);
                if pid == 0 || pid == self_pid {
                    continue;
                }
                let Some(exe) = get_process_exe_name(pid) else {
                    continue;
                };
                let key = exe.to_ascii_lowercase();
                let ignored = ignored_list.iter().any(|x| x.eq_ignore_ascii_case(&key));
                found.entry(key).or_insert_with(|| CaptureSessionInfo {
                    display_name: friendly_app_label(&exe),
                    process_name: exe,
                    pid,
                    ignored,
                });
            }
        }
    }

    found.into_values().collect()
}

/// Enumerate all playback (render) audio sessions grouped by lowercase executable name.
pub fn scan_playback_apps() -> Vec<PlaybackAppInfo> {
    ensure_com_init();
    let self_pid = std::process::id();
    let mut grouped: BTreeMap<String, PlaybackAppInfo> = BTreeMap::new();

    unsafe {
        let enumerator: IMMDeviceEnumerator =
            match CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) {
                Ok(e) => e,
                Err(_) => return vec![],
            };
        let collection = match enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
            Ok(c) => c,
            Err(_) => return vec![],
        };
        let dev_count = collection.GetCount().unwrap_or(0);

        for i in 0..dev_count {
            let Ok(device) = collection.Item(i) else {
                continue;
            };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(session_enum) = manager.GetSessionEnumerator() else {
                continue;
            };
            let sess_count = session_enum.GetCount().unwrap_or(0);

            for j in 0..sess_count {
                let Ok(ctl) = session_enum.GetSession(j) else {
                    continue;
                };
                let state = ctl.GetState().unwrap_or(AudioSessionStateInactive);
                if state != AudioSessionStateActive && state != AudioSessionStateInactive {
                    continue;
                }
                let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let pid = ctl2.GetProcessId().unwrap_or(0);
                if pid == 0 || pid == self_pid {
                    continue;
                }
                let Some(exe) = get_process_exe_name(pid) else {
                    continue;
                };
                let Ok(vol_ctl) = ctl.cast::<ISimpleAudioVolume>() else {
                    continue;
                };
                let volume = vol_ctl.GetMasterVolume().unwrap_or(1.0).clamp(0.0, 1.0);
                let muted = vol_ctl.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                let peak = ctl
                    .cast::<IAudioMeterInformation>()
                    .ok()
                    .and_then(|m| m.GetPeakValue().ok())
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0);
                let is_active = state == AudioSessionStateActive;

                let key = exe.to_ascii_lowercase();
                grouped
                    .entry(key)
                    .and_modify(|entry| {
                        if !entry.pids.contains(&pid) {
                            entry.pids.push(pid);
                        }
                        if is_active {
                            entry.active = true;
                            entry.volume = volume;
                            entry.muted = muted;
                        }
                        if peak > entry.peak {
                            entry.peak = peak;
                        }
                    })
                    .or_insert_with(|| PlaybackAppInfo {
                        display_name: friendly_app_label(&exe),
                        process_name: exe,
                        pids: vec![pid],
                        volume,
                        muted,
                        active: is_active,
                        peak,
                    });
            }
        }
    }

    let mut list: Vec<PlaybackAppInfo> = grouped.into_values().collect();
    list.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| {
                b.peak
                    .partial_cmp(&a.peak)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.process_name.cmp(&b.process_name))
    });
    list
}

/// Set volume and/or mute on all render sessions belonging to `target_process` (case-insensitive).
pub fn set_app_audio(target_process: &str, volume: Option<f32>, muted: Option<bool>) -> bool {
    ensure_com_init();
    let target_lower = target_process.to_ascii_lowercase();
    let mut affected = false;

    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return false;
        };
        let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return false;
        };
        let dev_count = collection.GetCount().unwrap_or(0);

        for i in 0..dev_count {
            let Ok(device) = collection.Item(i) else {
                continue;
            };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(session_enum) = manager.GetSessionEnumerator() else {
                continue;
            };
            let sess_count = session_enum.GetCount().unwrap_or(0);

            for j in 0..sess_count {
                let Ok(ctl) = session_enum.GetSession(j) else {
                    continue;
                };
                let Ok(ctl2) = ctl.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                let pid = ctl2.GetProcessId().unwrap_or(0);
                if pid == 0 {
                    continue;
                }
                let Some(exe) = get_process_exe_name(pid) else {
                    continue;
                };
                if exe.to_ascii_lowercase() != target_lower {
                    continue;
                }
                if let Ok(vol_ctl) = ctl.cast::<ISimpleAudioVolume>() {
                    if let Some(v) = volume {
                        let clamped = v.clamp(0.0, 1.0);
                        if vol_ctl.SetMasterVolume(clamped, std::ptr::null()).is_ok() {
                            affected = true;
                        }
                    }
                    if let Some(m) = muted {
                        if vol_ctl.SetMute(BOOL::from(m), std::ptr::null()).is_ok() {
                            affected = true;
                        }
                    }
                }
            }
        }
    }

    affected
}
