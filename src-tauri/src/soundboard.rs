use crate::mixer::{list_input_devices, AudioInputDevice, MicMixerConfig, MicMixerController, MicMixerStatus};
use cpal::traits::{DeviceTrait, HostTrait};
use rodio::{buffer::SamplesBuffer, OutputStream, Sink};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition};
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    HHOOK, MSG, MSLLHOOKSTRUCT, WH_MOUSE_LL, WM_HOTKEY, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDOWN,
    WM_USER,
};

const HOTKEY_ID_TRIGGER: i32 = 9001;
const WM_RELOAD_HOTKEY: u32 = WM_USER + 42;
const WM_HOOK_ENABLE: u32 = WM_USER + 43;
const WM_HOOK_DISABLE: u32 = WM_USER + 44;
const WM_HOTKEY_PAUSE: u32 = WM_USER + 45;
const WM_HOTKEY_RESUME: u32 = WM_USER + 46;
const WM_WHEEL_STEP: u32 = WM_USER + 47;
const WM_OVERLAY_CANCEL: u32 = WM_USER + 48;

const AUDIO_EXTS: &[&str] = &["wav", "mp3", "flac", "ogg", "m4a", "aac"];

const BUILTIN_SOUNDS: &[(&str, &[u8])] = &[
    ("01-星芒提示音.wav", include_bytes!("../../assets/sounds/01-星芒提示音.wav")),
    ("02-叮咚通知.wav", include_bytes!("../../assets/sounds/02-叮咚通知.wav")),
    ("03-清脆气泡.wav", include_bytes!("../../assets/sounds/03-清脆气泡.wav")),
    ("04-欢呼和弦.wav", include_bytes!("../../assets/sounds/04-欢呼和弦.wav")),
    ("05-转场低音.wav", include_bytes!("../../assets/sounds/05-转场低音.wav")),
];

pub fn ensure_builtin_sounds_dir() -> Option<String> {
    let base = dirs::config_dir()?;
    let dir = base.join("VoxDuck").join("sounds");
    if std::fs::create_dir_all(&dir).is_err() {
        return None;
    }
    for (name, bytes) in BUILTIN_SOUNDS {
        let target = dir.join(name);
        if !target.exists() {
            let _ = std::fs::write(&target, bytes);
        }
    }
    Some(dir.to_string_lossy().to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoundItem {
    pub id: String,
    pub name: String,
    pub path: String,
    pub ext: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AudioOutputDevice {
    pub name: String,
    pub is_default: bool,
    pub is_virtual: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoundboardConfig {
    /// Whether the global soundboard hotkey is active
    #[serde(default = "default_true")]
    pub hotkey_enabled: bool,
    /// Global hotkey combo string, e.g. "Alt+Q", "Alt+S", "Ctrl+Alt+Space", "F9"
    pub hotkey: String,
    /// Primary playback output device name (empty = system default; e.g. "CABLE Input (VB-Audio Virtual Cable)")
    pub output_device: String,
    /// Optional local monitor device so user hears what is sent to virtual cable
    pub monitor_enabled: bool,
    pub monitor_device: String,
    /// Playback gain 0.0 ..= 1.5
    pub volume: f32,
    /// Directories to auto-scan for audio files
    pub scan_dirs: Vec<String>,
    /// Individually pinned audio files
    pub extra_files: Vec<String>,
    /// Real-time mic-to-virtual-cable passthrough mixer (like MIXLINE)
    #[serde(default)]
    pub mic_mixer: MicMixerConfig,
}

impl Default for SoundboardConfig {
    fn default() -> Self {
        // Pick virtual cable by default if present on the machine
        let devices = list_output_devices();
        let default_virtual = devices
            .iter()
            .find(|d| d.is_virtual)
            .map(|d| d.name.clone())
            .unwrap_or_default();
        let default_monitor = devices
            .iter()
            .find(|d| d.is_default && !d.is_virtual)
            .map(|d| d.name.clone())
            .unwrap_or_default();

        let mut scan_dirs = Vec::new();
        if let Some(builtin_dir) = ensure_builtin_sounds_dir() {
            scan_dirs.push(builtin_dir);
        }
        for candidate in [r"D:\sounds", r"C:\Users\Public\Music"] {
            if Path::new(candidate).is_dir() {
                scan_dirs.push(candidate.to_string());
            }
        }
        if let Some(music_dir) = dirs::audio_dir() {
            if music_dir.is_dir() {
                let s = music_dir.to_string_lossy().to_string();
                if !scan_dirs.iter().any(|x| x.eq_ignore_ascii_case(&s)) {
                    scan_dirs.push(s);
                }
            }
        }

        Self {
            hotkey_enabled: true,
            hotkey: "Tab".into(),
            output_device: default_virtual,
            monitor_enabled: true,
            monitor_device: default_monitor,
            volume: 0.9,
            scan_dirs,
            extra_files: vec![],
            mic_mixer: MicMixerConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SoundboardStatePayload {
    pub open: bool,
    pub selected_index: usize,
    pub playing_path: Option<String>,
    pub items: Vec<SoundItem>,
    pub devices: Vec<AudioOutputDevice>,
    pub input_devices: Vec<AudioInputDevice>,
    pub mixer_status: MicMixerStatus,
    pub config: SoundboardConfig,
    pub hotkey_ok: bool,
    pub last_error: Option<String>,
}

/// Enumerate all active WASAPI playback devices via cpal on a clean MTA thread.
pub fn list_output_devices() -> Vec<AudioOutputDevice> {
    let handle = thread::spawn(|| {
        std::panic::catch_unwind(|| {
            let host = cpal::default_host();
            let default_name = host
                .default_output_device()
                .and_then(|d| d.name().ok())
                .unwrap_or_default();

            let mut result = Vec::new();
            if let Ok(devs) = host.output_devices() {
                for dev in devs {
                    if let Ok(name) = dev.name() {
                        let low = name.to_ascii_lowercase();
                        let is_virtual = low.contains("cable")
                            || low.contains("virtual")
                            || low.contains("mixline")
                            || low.contains("voicemeeter")
                            || low.contains("vb-audio")
                            || low.contains("sonar");
                        let is_default = name == default_name;
                        result.push(AudioOutputDevice {
                            name,
                            is_default,
                            is_virtual,
                        });
                    }
                }
            }
            // Prefer standard stereo "CABLE Input" ahead of 16ch virtual endpoints
            let rank = |d: &AudioOutputDevice| -> u8 {
                let low = d.name.to_ascii_lowercase();
                if low.contains("cable input") && !low.contains("16ch") {
                    0
                } else if d.is_virtual && !low.contains("16ch") {
                    1
                } else if d.is_virtual {
                    2
                } else if d.is_default {
                    3
                } else {
                    4
                }
            };
            result.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
            result
        })
        .unwrap_or_default()
    });
    handle.join().unwrap_or_default()
}

pub fn scan_sound_items(cfg: &SoundboardConfig) -> Vec<SoundItem> {
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let mut push_file = |p: &Path| {
        if items.len() >= 120 || !p.is_file() {
            return;
        }
        let Some(ext) = p.extension().and_then(|e| e.to_str()) else {
            return;
        };
        let ext_low = ext.to_ascii_lowercase();
        if !AUDIO_EXTS.contains(&ext_low.as_str()) {
            return;
        }
        let full = p.to_string_lossy().to_string();
        let key = full.to_ascii_lowercase();
        if !seen.insert(key) {
            return;
        }
        let name = p
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("audio")
            .to_string();
        items.push(SoundItem {
            id: full.clone(),
            name,
            path: full,
            ext: ext_low.to_uppercase(),
        });
    };

    for f in &cfg.extra_files {
        push_file(Path::new(f));
    }
    for dir in &cfg.scan_dirs {
        let root = Path::new(dir);
        if !root.is_dir() {
            continue;
        }
        if let Ok(entries) = std::fs::read_dir(root) {
            let mut paths: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|x| x.path()))
                .collect();
            paths.sort();
            for p in paths {
                if p.is_file() {
                    push_file(&p);
                } else if p.is_dir() {
                    // One level deep scan
                    if let Ok(sub) = std::fs::read_dir(&p) {
                        let mut sub_paths: Vec<PathBuf> =
                            sub.filter_map(|e| e.ok().map(|x| x.path())).collect();
                        sub_paths.sort();
                        for sp in sub_paths {
                            push_file(&sp);
                        }
                    }
                }
            }
        }
    }
    items
}

/// Parse hotkey string like "Alt+Q", "Ctrl+Shift+S", "F9" into Win32 modifiers + VK code.
pub fn parse_hotkey(spec: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = MOD_NOREPEAT;
    let mut vk: Option<u32> = None;

    for raw in spec.split('+') {
        let tok = raw.trim().to_ascii_uppercase();
        if tok.is_empty() {
            continue;
        }
        match tok.as_str() {
            "ALT" => mods |= MOD_ALT,
            "CTRL" | "CONTROL" => mods |= MOD_CONTROL,
            "SHIFT" => mods |= MOD_SHIFT,
            "SPACE" => vk = Some(0x20),
            "TAB" => vk = Some(0x09),
            "ENTER" => vk = Some(0x0D),
            "`" | "TILDE" | "BACKQUOTE" => vk = Some(0xC0),
            s if s.len() == 1 => {
                let b = s.as_bytes()[0];
                if (b'A'..=b'Z').contains(&b) || (b'0'..=b'9').contains(&b) {
                    vk = Some(b as u32);
                }
            }
            s if s.starts_with('F') => {
                if let Ok(n) = s[1..].parse::<u32>() {
                    if (1..=24).contains(&n) {
                        vk = Some(0x6F + n); // VK_F1 = 0x70
                    }
                }
            }
            _ => {}
        }
    }
    vk.map(|code| (mods, code))
}

struct PlaybackHandle {
    stop_flag: Arc<AtomicBool>,
}

struct SoundboardInner {
    open: bool,
    selected_index: usize,
    playing_path: Option<String>,
    hotkey_ok: bool,
    last_error: Option<String>,
    config: SoundboardConfig,
    items: Vec<SoundItem>,
    cached_devices: Vec<AudioOutputDevice>,
    cached_input_devices: Vec<AudioInputDevice>,
    active_play: Option<PlaybackHandle>,
    hotkey_thread_id: u32,
}

#[derive(Clone)]
pub struct SoundboardController {
    inner: Arc<Mutex<SoundboardInner>>,
    mixer: MicMixerController,
}

// Lock-free globals for temporary low-level mouse wheel hook while soundboard overlay is open.
// The hook NEVER locks a mutex, NEVER touches COM/cpal, and ONLY posts a tiny Win32 thread message.
static WHEEL_HOOK_HANDLE: AtomicIsize = AtomicIsize::new(0);
static HOOK_TARGET_TID: AtomicU32 = AtomicU32::new(0);

unsafe extern "system" fn low_level_mouse_proc(
    n_code: i32,
    w_param: WPARAM,
    l_param: LPARAM,
) -> LRESULT {
    if n_code >= 0 {
        let msg = w_param.0 as u32;
        let tid = HOOK_TARGET_TID.load(Ordering::Relaxed);
        if tid != 0 {
            if msg == WM_MOUSEWHEEL {
                let info = &*(l_param.0 as *const MSLLHOOKSTRUCT);
                let delta = ((info.mouseData >> 16) as u16) as i16;
                if delta != 0 {
                    // wParam: 0 = scroll up (-1), 1 = scroll down (+1)
                    let dir = if delta > 0 { 0usize } else { 1usize };
                    let _ = PostThreadMessageW(tid, WM_WHEEL_STEP, WPARAM(dir), LPARAM(0));
                    // Swallow wheel so underlying game/browser doesn't scroll while picking sound
                    return LRESULT(1);
                }
            } else if msg == WM_RBUTTONDOWN {
                let _ = PostThreadMessageW(tid, WM_OVERLAY_CANCEL, WPARAM(0), LPARAM(0));
            }
        }
    }
    let h = HHOOK(WHEEL_HOOK_HANDLE.load(Ordering::Relaxed) as *mut std::ffi::c_void);
    CallNextHookEx(h, n_code, w_param, l_param)
}

impl SoundboardController {
    pub fn new(mut initial_cfg: SoundboardConfig) -> Self {
        if let Some(builtin_dir) = ensure_builtin_sounds_dir() {
            if !initial_cfg
                .scan_dirs
                .iter()
                .any(|d| d.eq_ignore_ascii_case(&builtin_dir))
            {
                initial_cfg.scan_dirs.insert(0, builtin_dir);
            }
        }
        let items = scan_sound_items(&initial_cfg);
        let cached_devices = list_output_devices();
        let cached_input_devices = list_input_devices();
        let mixer = MicMixerController::new();
        mixer.sync(&initial_cfg.mic_mixer, &initial_cfg.output_device);
        Self {
            inner: Arc::new(Mutex::new(SoundboardInner {
                open: false,
                selected_index: 0,
                playing_path: None,
                hotkey_ok: false,
                last_error: None,
                config: initial_cfg,
                items,
                cached_devices,
                cached_input_devices,
                active_play: None,
                hotkey_thread_id: 0,
            })),
            mixer,
        }
    }

    pub fn stop_mixer(&self) {
        self.mixer.stop();
    }

    pub fn get_state(&self) -> SoundboardStatePayload {
        let g = self.inner.lock().unwrap();
        SoundboardStatePayload {
            open: g.open,
            selected_index: g.selected_index,
            playing_path: g.playing_path.clone(),
            items: g.items.clone(),
            devices: g.cached_devices.clone(),
            input_devices: g.cached_input_devices.clone(),
            mixer_status: self.mixer.get_status(),
            config: g.config.clone(),
            hotkey_ok: g.hotkey_ok,
            last_error: g.last_error.clone(),
        }
    }

    pub fn update_config(&self, app: &AppHandle, new_cfg: SoundboardConfig) -> SoundboardStatePayload {
        self.mixer.sync(&new_cfg.mic_mixer, &new_cfg.output_device);
        let items = scan_sound_items(&new_cfg);
        let devices = list_output_devices();
        let input_devices = list_input_devices();
        let tid = {
            let mut g = self.inner.lock().unwrap();
            let hotkey_changed =
                g.config.hotkey != new_cfg.hotkey || g.config.hotkey_enabled != new_cfg.hotkey_enabled;
            g.config = new_cfg;
            g.items = items;
            g.cached_devices = devices;
            g.cached_input_devices = input_devices;
            if g.selected_index >= g.items.len() {
                g.selected_index = 0;
            }
            if hotkey_changed {
                g.hotkey_thread_id
            } else {
                0
            }
        };
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_RELOAD_HOTKEY, WPARAM(0), LPARAM(0));
            }
        }
        let payload = self.get_state();
        let _ = app.emit("voxduck://soundboard", &payload);
        payload
    }

    pub fn rescan(&self, app: &AppHandle) -> SoundboardStatePayload {
        let cfg = self.inner.lock().unwrap().config.clone();
        let items = scan_sound_items(&cfg);
        let devices = list_output_devices();
        let input_devices = list_input_devices();
        {
            let mut g = self.inner.lock().unwrap();
            g.items = items;
            g.cached_devices = devices;
            g.cached_input_devices = input_devices;
            if g.selected_index >= g.items.len() {
                g.selected_index = 0;
            }
        }
        let payload = self.get_state();
        let _ = app.emit("voxduck://soundboard", &payload);
        payload
    }

    pub fn set_hotkey_paused(&self, paused: bool) {
        let tid = self.inner.lock().unwrap().hotkey_thread_id;
        if tid != 0 {
            let msg = if paused {
                WM_HOTKEY_PAUSE
            } else {
                WM_HOTKEY_RESUME
            };
            unsafe {
                let _ = PostThreadMessageW(tid, msg, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn open_overlay(&self, app: &AppHandle) {
        let (tid, items_empty) = {
            let mut g = self.inner.lock().unwrap();
            if g.items.is_empty() {
                g.items = scan_sound_items(&g.config);
            }
            if g.selected_index >= g.items.len() {
                g.selected_index = 0;
            }
            g.open = true;
            (g.hotkey_thread_id, g.items.is_empty())
        };

        if let Some(win) = app.get_webview_window("soundboard") {
            let (sw, sh) = crate::theme::get_primary_screen_size();
            let scale = win.scale_factor().unwrap_or(1.0);
            let win_w = (320.0 * scale).round() as i32;
            let win_h = (360.0 * scale).round() as i32;
            let pad = (16.0 * scale).round() as i32;

            let (cx, cy) = crate::theme::get_cursor_pos().unwrap_or((sw / 2, sh / 2));
            let x = (cx - win_w / 2).clamp(pad, (sw - win_w - pad).max(pad));
            let y = (cy - win_h / 2).clamp(pad, (sh - win_h - pad).max(pad));
            let _ = win.set_position(PhysicalPosition::new(x, y));
            let _ = win.show();
            let _ = win.set_focus();
        }

        if tid != 0 && !items_empty {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_HOOK_ENABLE, WPARAM(0), LPARAM(0));
            }
        }

        let payload = self.get_state();
        let _ = app.emit("voxduck://soundboard", &payload);
    }

    pub fn close_overlay(&self, app: &AppHandle) {
        let tid = {
            let mut g = self.inner.lock().unwrap();
            g.open = false;
            g.hotkey_thread_id
        };
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_HOOK_DISABLE, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(win) = app.get_webview_window("soundboard") {
            let _ = win.hide();
        }
        let payload = self.get_state();
        let _ = app.emit("voxduck://soundboard", &payload);
    }

    pub fn scroll_selection(&self, app: &AppHandle, delta: isize) {
        {
            let mut g = self.inner.lock().unwrap();
            let n = g.items.len();
            if n == 0 {
                return;
            }
            let next = ((g.selected_index as isize) + delta).rem_euclid(n as isize) as usize;
            g.selected_index = next;
        }
        let payload = self.get_state();
        let _ = app.emit("voxduck://soundboard", &payload);
    }

    pub fn set_selected_index(&self, app: &AppHandle, idx: usize) {
        {
            let mut g = self.inner.lock().unwrap();
            if idx < g.items.len() {
                g.selected_index = idx;
            }
        }
        let payload = self.get_state();
        let _ = app.emit("voxduck://soundboard", &payload);
    }

    pub fn handle_hotkey_press(&self, app: &AppHandle) {
        let is_open = self.inner.lock().unwrap().open;
        if !is_open {
            self.open_overlay(app);
        } else {
            // Second press of the hotkey: play currently selected item and close overlay!
            let selected_path = {
                let g = self.inner.lock().unwrap();
                g.items.get(g.selected_index).map(|i| i.path.clone())
            };
            self.close_overlay(app);
            if let Some(path) = selected_path {
                let _ = self.play_file(app, &path);
            }
        }
    }

    pub fn stop_playback(&self, app: &AppHandle) {
        {
            let mut g = self.inner.lock().unwrap();
            if let Some(h) = g.active_play.take() {
                h.stop_flag.store(true, Ordering::Relaxed);
            }
            g.playing_path = None;
        }
        let payload = self.get_state();
        let _ = app.emit("voxduck://soundboard", &payload);
    }

    pub fn play_file(&self, app: &AppHandle, path: &str) -> Result<(), String> {
        if !Path::new(path).is_file() {
            return Err(format!("找不到音频文件: {path}"));
        }

        // Cancel any currently playing clip first
        let (cfg, stop_flag) = {
            let mut g = self.inner.lock().unwrap();
            if let Some(prev) = g.active_play.take() {
                prev.stop_flag.store(true, Ordering::Relaxed);
            }
            let flag = Arc::new(AtomicBool::new(false));
            g.active_play = Some(PlaybackHandle {
                stop_flag: flag.clone(),
            });
            g.playing_path = Some(path.to_string());
            g.last_error = None;
            (g.config.clone(), flag)
        };

        let _ = app.emit("voxduck://soundboard", &self.get_state());

        let path_owned = path.to_string();
        let ctrl = self.clone();
        let app_clone = app.clone();

        // Spawn primary playback thread (virtual cable or chosen device)
        let primary_dev_name = cfg.output_device.clone();
        // Resolve default monitor device on a safe MTA worker thread (never call cpal on caller thread)
        let monitor_dev_name = if cfg.monitor_enabled {
            let resolved_mon = if cfg.monitor_device.trim().is_empty() {
                self.inner
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .cached_devices
                    .iter()
                    .find(|d| d.is_default)
                    .map(|d| d.name.clone())
                    .unwrap_or_default()
            } else {
                cfg.monitor_device.clone()
            };
            if !resolved_mon.is_empty() && resolved_mon != cfg.output_device {
                Some(resolved_mon)
            } else {
                None
            }
        } else {
            None
        };
        let vol = cfg.volume.clamp(0.05, 1.5);

        // Optional simultaneous local monitor thread (so user hears what plays to virtual cable)
        if let Some(mon_name) = monitor_dev_name {
            let p_mon = path_owned.clone();
            let flag_mon = stop_flag.clone();
            thread::spawn(move || {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _ = play_on_device_blocking(&p_mon, &mon_name, vol * 0.85, &flag_mon);
                }));
            });
        }

        thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                play_on_device_blocking(&path_owned, &primary_dev_name, vol, &stop_flag)
            }));
            let res = match outcome {
                Ok(r) => r,
                Err(_) => Err("音频播放设备异常，请换一个非 16ch 立体声声卡重试".into()),
            };
            let mut g = ctrl.inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.playing_path.as_deref() == Some(path_owned.as_str()) {
                g.playing_path = None;
            }
            if let Err(e) = res {
                g.last_error = Some(e);
            }
            drop(g);
            let _ = app_clone.emit("voxduck://soundboard", &ctrl.get_state());
        });

        Ok(())
    }

    pub fn start_hotkey_loop(&self, app: AppHandle) {
        let ctrl = self.clone();

        thread::spawn(move || unsafe {
            let tid = windows::Win32::System::Threading::GetCurrentThreadId();
            HOOK_TARGET_TID.store(tid, Ordering::Relaxed);
            {
                let mut g = ctrl.inner.lock().unwrap();
                g.hotkey_thread_id = tid;
            }

            let register_current = |ctrl: &SoundboardController| {
                let _ = UnregisterHotKey(None, HOTKEY_ID_TRIGGER);
                let (enabled, hk_str) = {
                    let g = ctrl.inner.lock().unwrap();
                    (g.config.hotkey_enabled, g.config.hotkey.clone())
                };
                if !enabled {
                    let mut g = ctrl.inner.lock().unwrap();
                    g.hotkey_ok = false;
                    g.last_error = None;
                    return;
                }
                let ok = if let Some((mods, vk)) = parse_hotkey(&hk_str) {
                    RegisterHotKey(None, HOTKEY_ID_TRIGGER, mods, vk).is_ok()
                } else {
                    false
                };
                let mut g = ctrl.inner.lock().unwrap();
                g.hotkey_ok = ok;
                if !ok {
                    g.last_error = Some(format!("快捷键 {hk_str} 注册失败（可能被其他软件占用）"));
                } else {
                    g.last_error = None;
                }
            };

            register_current(&ctrl);
            let _ = app.emit("voxduck://soundboard", &ctrl.get_state());

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                match msg.message {
                    WM_HOTKEY if msg.wParam.0 as i32 == HOTKEY_ID_TRIGGER => {
                        ctrl.handle_hotkey_press(&app);
                    }
                    WM_RELOAD_HOTKEY => {
                        register_current(&ctrl);
                        let _ = app.emit("voxduck://soundboard", &ctrl.get_state());
                    }
                    WM_HOTKEY_PAUSE => {
                        let _ = UnregisterHotKey(None, HOTKEY_ID_TRIGGER);
                    }
                    WM_HOTKEY_RESUME => {
                        register_current(&ctrl);
                        let _ = app.emit("voxduck://soundboard", &ctrl.get_state());
                    }
                    WM_HOOK_ENABLE => {
                        if WHEEL_HOOK_HANDLE.load(Ordering::Relaxed) == 0 {
                            if let Ok(hhook) = SetWindowsHookExW(
                                WH_MOUSE_LL,
                                Some(low_level_mouse_proc),
                                HINSTANCE::default(),
                                0,
                            ) {
                                WHEEL_HOOK_HANDLE.store(hhook.0 as isize, Ordering::Relaxed);
                            }
                        }
                    }
                    WM_HOOK_DISABLE => {
                        let raw = WHEEL_HOOK_HANDLE.swap(0, Ordering::Relaxed);
                        if raw != 0 {
                            let _ = UnhookWindowsHookEx(HHOOK(raw as *mut std::ffi::c_void));
                        }
                    }
                    WM_WHEEL_STEP => {
                        let delta: isize = if msg.wParam.0 == 0 { -1 } else { 1 };
                        ctrl.scroll_selection(&app, delta);
                    }
                    WM_OVERLAY_CANCEL => {
                        ctrl.close_overlay(&app);
                    }
                    WM_QUIT => break,
                    _ => {}
                }
            }

            let raw = WHEEL_HOOK_HANDLE.swap(0, Ordering::Relaxed);
            if raw != 0 {
                let _ = UnhookWindowsHookEx(HHOOK(raw as *mut std::ffi::c_void));
            }
            let _ = UnregisterHotKey(None, HOTKEY_ID_TRIGGER);
        });
    }
}

fn find_cpal_output_device(device_name: &str) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if device_name.trim().is_empty() {
        return host
            .default_output_device()
            .ok_or_else(|| "未找到默认音频输出设备".into());
    }
    if let Ok(devs) = host.output_devices() {
        for d in devs {
            if let Ok(n) = d.name() {
                if n == device_name || n.eq_ignore_ascii_case(device_name) {
                    return Ok(d);
                }
            }
        }
    }
    // Partial substring fallback (e.g. "CABLE Input")
    let low = device_name.to_ascii_lowercase();
    if let Ok(devs) = host.output_devices() {
        for d in devs {
            if let Ok(n) = d.name() {
                if n.to_ascii_lowercase().contains(&low) {
                    return Ok(d);
                }
            }
        }
    }
    Err(format!("找不到音频输出设备: {device_name}"))
}

/// Decode any supported audio file (WAV/MP3/FLAC/OGG/M4A/AAC) into interleaved f32 PCM
/// using a seekable in-memory Cursor (providing exact byte_len so symphonia never hits SeekError).
fn decode_audio_file(file_path: &str) -> Result<(u16, u32, Vec<f32>), String> {
    let bytes = std::fs::read(file_path).map_err(|e| format!("无法读取音频文件: {e}"))?;
    let mut hint = Hint::new();
    if let Some(ext) = Path::new(file_path).extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let mss = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("无法识别音频格式: {e}"))?;

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| "文件中没有可播放的音轨".to_string())?;
    let track_id = track.id;

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("不支持的音频编码: {e}"))?;

    let mut channels: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut all_samples: Vec<f32> = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(ref e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                if sample_buf.is_none() {
                    let spec = *decoded.spec();
                    channels = spec.channels.count().max(1) as u16;
                    sample_rate = spec.rate.max(8000);
                    sample_buf = Some(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
                }
                if let Some(buf) = sample_buf.as_mut() {
                    buf.copy_interleaved_ref(decoded);
                    all_samples.extend_from_slice(buf.samples());
                }
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        }
    }

    if all_samples.is_empty() || channels == 0 || sample_rate == 0 {
        return Err("音频解码结果为空".into());
    }
    Ok((channels, sample_rate, all_samples))
}

fn play_on_device_blocking(
    file_path: &str,
    device_name: &str,
    volume: f32,
    stop_flag: &Arc<AtomicBool>,
) -> Result<(), String> {
    let (channels, sample_rate, samples) = decode_audio_file(file_path)?;
    let device = find_cpal_output_device(device_name)?;
    let (_stream, stream_handle) = OutputStream::try_from_device(&device)
        .map_err(|e| format!("打开声卡失败 ({device_name}): {e}"))?;
    let sink = Sink::try_new(&stream_handle).map_err(|e| format!("创建音轨失败: {e}"))?;
    sink.set_volume(volume);
    sink.append(SamplesBuffer::new(channels, sample_rate, samples));

    while !sink.empty() {
        if stop_flag.load(Ordering::Relaxed) {
            sink.stop();
            break;
        }
        thread::sleep(std::time::Duration::from_millis(25));
    }
    Ok(())
}
