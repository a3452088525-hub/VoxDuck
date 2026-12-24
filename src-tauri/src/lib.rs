mod audio;
mod config;
mod engine;
mod mixer;
mod soundboard;
mod theme;

use audio::set_app_audio;
use config::{AppConfig, DuckAction, DuckPair, SourceChannel};
use engine::{AudioEngine, EngineSnapshot};
use serde::Serialize;
use soundboard::{SoundboardConfig, SoundboardController, SoundboardStatePayload};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, State, WindowEvent};
use theme::{
    apply_win11_glass, get_cursor_pos, get_primary_screen_size, get_window_rect_raw,
    read_system_theme,
};

struct AppState {
    engine: AudioEngine,
    soundboard: SoundboardController,
    pill_dragging: Arc<AtomicBool>,
    main_busy: Arc<AtomicBool>,
    flyout_busy: Arc<AtomicBool>,
    flyout_level2: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Serialize)]
struct PillDockPayload {
    docked: bool,
    side: String,
}

#[derive(Debug, Clone, Serialize)]
struct MorphOriginPayload {
    origin_x: String,
    origin_y: String,
    side: String,
    tab: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct FlyoutOpenPayload {
    side: String,
}

fn normalize_proc(raw: &str) -> String {
    let s = raw.trim().to_ascii_lowercase();
    if s == "*" || s.is_empty() {
        return s;
    }
    if s.ends_with(".exe") {
        s
    } else {
        format!("{s}.exe")
    }
}

#[tauri::command]
fn get_state(state: State<'_, AppState>) -> EngineSnapshot {
    state.engine.get_snapshot()
}

#[tauri::command]
fn update_config(
    app: AppHandle,
    state: State<'_, AppState>,
    config: AppConfig,
) -> Result<EngineSnapshot, String> {
    let updated = state.engine.update_config(config)?;
    sync_pill_visibility(&app, updated.show_pill);
    sync_main_glass(&app, updated.clear_glass);
    Ok(state.engine.tick_once())
}

#[tauri::command]
fn toggle_enabled(app: AppHandle, state: State<'_, AppState>) -> Result<EngineSnapshot, String> {
    let cur = state.engine.get_config();
    let updated = state.engine.set_enabled(!cur.enabled)?;
    sync_pill_visibility(&app, updated.show_pill);
    Ok(state.engine.tick_once())
}

#[tauri::command]
fn toggle_manual_test(state: State<'_, AppState>) -> EngineSnapshot {
    state.engine.toggle_manual_test();
    state.engine.tick_once()
}

#[tauri::command]
fn toggle_clear_glass(app: AppHandle, state: State<'_, AppState>) -> Result<EngineSnapshot, String> {
    let mut cfg = state.engine.get_config();
    cfg.clear_glass = !cfg.clear_glass;
    state.engine.update_config(cfg.clone())?;
    sync_main_glass(&app, cfg.clear_glass);
    Ok(state.engine.tick_once())
}

#[tauri::command]
fn set_pill_dragging(state: State<'_, AppState>, dragging: bool) {
    state.pill_dragging.store(dragging, Ordering::Relaxed);
}

#[tauri::command]
fn set_main_busy(state: State<'_, AppState>, busy: bool) {
    state.main_busy.store(busy, Ordering::Relaxed);
}

#[tauri::command]
fn set_flyout_busy(state: State<'_, AppState>, busy: bool) {
    state.flyout_busy.store(busy, Ordering::Relaxed);
}

#[tauri::command]
fn set_flyout_level2(state: State<'_, AppState>, open: bool) {
    state.flyout_level2.store(open, Ordering::Relaxed);
}

#[tauri::command]
fn open_flyout_from_orb(app: AppHandle) {
    let Some(flyout) = app.get_webview_window("flyout") else {
        return;
    };
    if flyout.is_visible().unwrap_or(false) {
        return;
    }
    let (sw, sh) = get_primary_screen_size();
    let mut side = "right".to_string();

    if let Some(pill) = app.get_webview_window("pill") {
        if let (Ok(pill_hwnd), Ok(fly_hwnd)) = (pill.hwnd(), flyout.hwnd()) {
            if let (Some((pl, pt, pr, pb)), Some((fl, ft, fr, fb))) = (
                get_window_rect_raw(pill_hwnd.0 as isize),
                get_window_rect_raw(fly_hwnd.0 as isize),
            ) {
                let scale = pill.scale_factor().unwrap_or(1.0);
                let orb_cx = (pl + pr) / 2;
                let orb_cy = (pt + pb) / 2;
                let orb_r = (26.0 * scale).round() as i32;
                let gap = (14.0 * scale).round() as i32;
                let pad = (10.0 * scale).round() as i32;
                let fw = (fr - fl).max((640.0 * scale).round() as i32);
                let fh = (fb - ft).max((390.0 * scale).round() as i32);

                let on_right = orb_cx >= sw / 2;
                side = if on_right { "right".into() } else { "left".into() };
                let target_x = if on_right {
                    (orb_cx - orb_r - gap - fw).clamp(pad, (sw - fw - pad).max(pad))
                } else {
                    (orb_cx + orb_r + gap).clamp(pad, (sw - fw - pad).max(pad))
                };
                let target_y = (orb_cy - fh / 2).clamp(pad, (sh - fh - pad).max(pad));
                let _ = flyout.set_position(PhysicalPosition::new(target_x, target_y));
            }
        }
    }

    let _ = app.emit("voxduck://flyout-open", FlyoutOpenPayload { side });
    let _ = flyout.show();
    let _ = flyout.set_focus();
}

#[tauri::command]
fn close_flyout(app: AppHandle, state: State<'_, AppState>) {
    state.flyout_busy.store(false, Ordering::Relaxed);
    state.flyout_level2.store(false, Ordering::Relaxed);
    if let Some(flyout) = app.get_webview_window("flyout") {
        let _ = flyout.hide();
    }
}

#[tauri::command]
fn set_hotkey_paused(state: State<'_, AppState>, paused: bool) {
    state.soundboard.set_hotkey_paused(paused);
}

#[tauri::command]
fn upsert_pair(
    state: State<'_, AppState>,
    source_channel: Option<SourceChannel>,
    source_process: String,
    target_process: String,
    action: DuckAction,
    target_volume: f32,
    enabled: bool,
) -> Result<EngineSnapshot, String> {
    let channel = source_channel.unwrap_or(SourceChannel::Mic);
    let src = normalize_proc(&source_process);
    let tgt = normalize_proc(&target_process);
    if src.is_empty() || tgt.is_empty() || tgt == "*" {
        return Err("无效的配对进程名".into());
    }
    if src == tgt {
        return Err("不能将同一应用连向自己".into());
    }

    let mut cfg = state.engine.get_config();
    let id = format!("{}:{src}->{tgt}", channel.as_str());
    if let Some(existing) = cfg.pairs.iter_mut().find(|p| {
        p.source_channel == channel
            && p.source_process.eq_ignore_ascii_case(&src)
            && p.target_process.eq_ignore_ascii_case(&tgt)
    }) {
        existing.action = action;
        existing.target_volume = target_volume.clamp(0.0, 1.0);
        existing.enabled = enabled;
    } else {
        cfg.pairs.push(DuckPair {
            id,
            source_channel: channel,
            source_process: src.clone(),
            target_process: tgt.clone(),
            enabled,
            action,
            target_volume: target_volume.clamp(0.0, 1.0),
        });
    }

    match channel {
        SourceChannel::Mic => {
            if !cfg.pinned_sources.iter().any(|x| x.eq_ignore_ascii_case(&src)) {
                cfg.pinned_sources.push(src);
            }
        }
        SourceChannel::Speaker => {
            if !cfg
                .pinned_speaker_sources
                .iter()
                .any(|x| x.eq_ignore_ascii_case(&src))
            {
                cfg.pinned_speaker_sources.push(src);
            }
        }
    }
    if !cfg.pinned_targets.iter().any(|x| x.eq_ignore_ascii_case(&tgt)) {
        cfg.pinned_targets.push(tgt);
    }

    state.engine.update_config(cfg)?;
    Ok(state.engine.tick_once())
}

#[tauri::command]
fn remove_pair(state: State<'_, AppState>, id: String) -> Result<EngineSnapshot, String> {
    let mut cfg = state.engine.get_config();
    cfg.pairs.retain(|p| p.id != id);
    state.engine.update_config(cfg)?;
    Ok(state.engine.tick_once())
}

#[tauri::command]
fn add_pinned_node(
    state: State<'_, AppState>,
    side: String,
    process_name: String,
) -> Result<EngineSnapshot, String> {
    let norm = normalize_proc(&process_name);
    if norm.is_empty() {
        return Err("进程名不能为空".into());
    }
    let mut cfg = state.engine.get_config();
    if side == "source" || side == "mic" {
        if !cfg.pinned_sources.iter().any(|x| x.eq_ignore_ascii_case(&norm)) {
            cfg.pinned_sources.push(norm);
        }
    } else if side == "speaker" {
        if !cfg
            .pinned_speaker_sources
            .iter()
            .any(|x| x.eq_ignore_ascii_case(&norm))
        {
            cfg.pinned_speaker_sources.push(norm);
        }
    } else if !cfg.pinned_targets.iter().any(|x| x.eq_ignore_ascii_case(&norm)) {
        cfg.pinned_targets.push(norm);
    }
    state.engine.update_config(cfg)?;
    Ok(state.engine.tick_once())
}

#[tauri::command]
fn toggle_ignore_capture_app(
    state: State<'_, AppState>,
    process_name: String,
) -> Result<EngineSnapshot, String> {
    let mut cfg = state.engine.get_config();
    let norm = normalize_proc(&process_name);
    if cfg
        .ignored_capture_apps
        .iter()
        .any(|x| x.eq_ignore_ascii_case(&norm))
    {
        cfg.ignored_capture_apps
            .retain(|x| !x.eq_ignore_ascii_case(&norm));
    } else if !norm.is_empty() {
        cfg.ignored_capture_apps.push(norm);
    }
    state.engine.update_config(cfg)?;
    Ok(state.engine.tick_once())
}

#[tauri::command]
fn set_live_app_volume(
    state: State<'_, AppState>,
    process_name: String,
    volume: Option<f32>,
    muted: Option<bool>,
) -> EngineSnapshot {
    let _ = set_app_audio(&process_name, volume, muted);
    state.engine.tick_once()
}

#[tauri::command]
fn toggle_pill_window(
    app: AppHandle,
    state: State<'_, AppState>,
    visible: Option<bool>,
) -> Result<EngineSnapshot, String> {
    let mut cfg = state.engine.get_config();
    let next = visible.unwrap_or(!cfg.show_pill);
    cfg.show_pill = next;
    state.engine.update_config(cfg)?;
    sync_pill_visibility(&app, next);
    Ok(state.engine.tick_once())
}

// --- Soundboard IPC Commands ---

#[tauri::command]
fn get_soundboard_state(state: State<'_, AppState>) -> SoundboardStatePayload {
    state.soundboard.get_state()
}

#[tauri::command]
fn update_soundboard_config(
    app: AppHandle,
    state: State<'_, AppState>,
    sb_config: SoundboardConfig,
) -> Result<SoundboardStatePayload, String> {
    let mut cfg = state.engine.get_config();
    cfg.soundboard = sb_config.clone();
    state.engine.update_config(cfg)?;
    Ok(state.soundboard.update_config(&app, sb_config))
}

#[tauri::command]
fn add_sound_path(
    app: AppHandle,
    state: State<'_, AppState>,
    raw_path: String,
) -> Result<SoundboardStatePayload, String> {
    let cleaned = raw_path.trim().trim_matches('"').to_string();
    if cleaned.is_empty() {
        return Err("路径不能为空".into());
    }
    let p = Path::new(&cleaned);
    if !p.exists() {
        return Err(format!("路径不存在: {cleaned}"));
    }
    let mut cfg = state.engine.get_config();
    if p.is_dir() {
        if !cfg
            .soundboard
            .scan_dirs
            .iter()
            .any(|x| x.eq_ignore_ascii_case(&cleaned))
        {
            cfg.soundboard.scan_dirs.push(cleaned);
        }
    } else if !cfg
        .soundboard
        .extra_files
        .iter()
        .any(|x| x.eq_ignore_ascii_case(&cleaned))
    {
        cfg.soundboard.extra_files.push(cleaned);
    }
    let sb_cfg = cfg.soundboard.clone();
    state.engine.update_config(cfg)?;
    Ok(state.soundboard.update_config(&app, sb_cfg))
}

#[tauri::command]
fn remove_sound_path(
    app: AppHandle,
    state: State<'_, AppState>,
    raw_path: String,
) -> Result<SoundboardStatePayload, String> {
    let mut cfg = state.engine.get_config();
    cfg.soundboard
        .scan_dirs
        .retain(|x| !x.eq_ignore_ascii_case(&raw_path));
    cfg.soundboard
        .extra_files
        .retain(|x| !x.eq_ignore_ascii_case(&raw_path));
    let sb_cfg = cfg.soundboard.clone();
    state.engine.update_config(cfg)?;
    Ok(state.soundboard.update_config(&app, sb_cfg))
}

#[tauri::command]
fn rescan_soundboard(app: AppHandle, state: State<'_, AppState>) -> SoundboardStatePayload {
    state.soundboard.rescan(&app)
}

#[tauri::command]
fn play_sound_file(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    close_after: Option<bool>,
) -> Result<SoundboardStatePayload, String> {
    if close_after.unwrap_or(false) {
        state.soundboard.close_overlay(&app);
    }
    state.soundboard.play_file(&app, &path)?;
    Ok(state.soundboard.get_state())
}

#[tauri::command]
fn stop_sound_playback(app: AppHandle, state: State<'_, AppState>) -> SoundboardStatePayload {
    state.soundboard.stop_playback(&app);
    state.soundboard.get_state()
}

#[tauri::command]
fn select_sound_index(
    app: AppHandle,
    state: State<'_, AppState>,
    index: usize,
) -> SoundboardStatePayload {
    state.soundboard.set_selected_index(&app, index);
    state.soundboard.get_state()
}

#[tauri::command]
fn open_soundboard_overlay(app: AppHandle, state: State<'_, AppState>) {
    state.soundboard.open_overlay(&app);
}

#[tauri::command]
fn close_soundboard_overlay(app: AppHandle, state: State<'_, AppState>) {
    state.soundboard.close_overlay(&app);
}

// --- Orb Morph Expand / Collapse ---

#[tauri::command]
fn expand_from_orb(app: AppHandle, tab: Option<String>) {
    if let Some(flyout) = app.get_webview_window("flyout") {
        let _ = flyout.hide();
    }
    let Some(main_win) = app.get_webview_window("main") else {
        return;
    };

    let (sw, sh) = get_primary_screen_size();
    let mut origin_x = "98%".to_string();
    let mut origin_y = "32%".to_string();
    let mut side = "right".to_string();

    if let Some(pill) = app.get_webview_window("pill") {
        if let (Ok(pill_hwnd), Ok(main_hwnd)) = (pill.hwnd(), main_win.hwnd()) {
            if let (Some((pl, pt, pr, pb)), Some((ml, mt, mr, mb))) = (
                get_window_rect_raw(pill_hwnd.0 as isize),
                get_window_rect_raw(main_hwnd.0 as isize),
            ) {
                let orb_cx = (pl + pr) / 2;
                let orb_cy = (pt + pb) / 2;
                let mw = (mr - ml).max(600);
                let mh = (mb - mt).max(460);
                let pad = 12;

                let on_right = orb_cx >= sw / 2;
                side = if on_right { "right".into() } else { "left".into() };
                let target_x = if on_right {
                    (sw - mw - pad).max(pad)
                } else {
                    pad
                };
                let target_y = (orb_cy - mh / 3).clamp(pad, (sh - mh - pad).max(pad));

                let _ = main_win.set_position(PhysicalPosition::new(target_x, target_y));

                let rel_x = ((orb_cx - target_x) as f32 / mw as f32 * 100.0).clamp(4.0, 96.0);
                let rel_y = ((orb_cy - target_y) as f32 / mh as f32 * 100.0).clamp(6.0, 94.0);
                origin_x = format!("{rel_x:.1}%");
                origin_y = format!("{rel_y:.1}%");
            }
        }
        let _ = pill.hide();
    }

    let _ = app.emit(
        "voxduck://morph-open",
        MorphOriginPayload {
            origin_x,
            origin_y,
            side,
            tab,
        },
    );
    let _ = main_win.show();
    let _ = main_win.unminimize();
    let _ = main_win.set_focus();
}

#[tauri::command]
fn collapse_to_orb(app: AppHandle, state: State<'_, AppState>) {
    if let Some(main_win) = app.get_webview_window("main") {
        let _ = main_win.hide();
    }
    if let Some(flyout) = app.get_webview_window("flyout") {
        let _ = flyout.hide();
    }
    if state.engine.get_config().show_pill {
        if let Some(pill) = app.get_webview_window("pill") {
            let _ = pill.show();
        }
    }
}

#[tauri::command]
fn show_main_window(app: AppHandle) {
    expand_from_orb(app, None);
}

#[tauri::command]
fn hide_main_window(app: AppHandle, state: State<'_, AppState>) {
    collapse_to_orb(app, state);
}

fn sync_pill_visibility(app: &AppHandle, show: bool) {
    if let Some(pill) = app.get_webview_window("pill") {
        if show {
            let _ = pill.show();
        } else {
            let _ = pill.hide();
        }
    }
}

fn sync_main_glass(app: &AppHandle, clear_glass: bool) {
    let th = read_system_theme();
    if let Some(main_win) = app.get_webview_window("main") {
        if let Ok(hwnd) = main_win.hwnd() {
            apply_win11_glass(hwnd.0 as isize, th.is_dark, clear_glass);
        }
    }
    if let Some(sb_win) = app.get_webview_window("soundboard") {
        if let Ok(hwnd) = sb_win.hwnd() {
            apply_win11_glass(hwnd.0 as isize, th.is_dark, true);
        }
    }
}

fn animate_pill_x(pill: &tauri::WebviewWindow, from_x: i32, to_x: i32, y: i32) {
    if (from_x - to_x).abs() <= 2 {
        let _ = pill.set_position(PhysicalPosition::new(to_x, y));
        return;
    }
    let steps = 7;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let eased = 1.0 - (1.0 - t).powi(3);
        let cur_x = from_x as f32 + (to_x - from_x) as f32 * eased;
        let _ = pill.set_position(PhysicalPosition::new(cur_x.round() as i32, y));
        thread::sleep(Duration::from_millis(8));
    }
}

fn start_pill_dock_loop(
    app: AppHandle,
    engine: AudioEngine,
    pill_dragging: Arc<AtomicBool>,
    main_busy: Arc<AtomicBool>,
    flyout_busy: Arc<AtomicBool>,
    flyout_level2: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(450));

        let mut side_right = true;
        let mut is_docked = false;
        let mut was_visible = false;
        let mut last_hover = Instant::now();
        let mut last_dark = read_system_theme().is_dark;
        let mut initialized = false;
        let mut main_outside_since: Option<Instant> = None;
        let mut auto_collapse_sent = false;
        let mut flyout_outside_since: Option<Instant> = None;
        let mut flyout_close_sent = false;

        loop {
            thread::sleep(Duration::from_millis(32));

            let cur_theme = read_system_theme();
            if cur_theme.is_dark != last_dark {
                last_dark = cur_theme.is_dark;
                let clear = engine.get_config().clear_glass;
                sync_main_glass(&app, clear);
            }

            // Auto-retract floating card-stack flyout after 3s with cursor outside the ACTUAL visible cards & orb
            let flyout_open = if let Some(flyout) = app.get_webview_window("flyout") {
                if flyout.is_visible().unwrap_or(false) {
                    if flyout_busy.load(Ordering::Relaxed) {
                        flyout_outside_since = None;
                        flyout_close_sent = false;
                    } else if let (Ok(f_hwnd), Some((cx, cy))) =
                        (flyout.hwnd(), get_cursor_pos())
                    {
                        let scale = flyout.scale_factor().unwrap_or(1.0);
                        let l2_open = flyout_level2.load(Ordering::Relaxed);
                        let in_flyout = get_window_rect_raw(f_hwnd.0 as isize)
                            .map(|(l, t, r, b)| {
                                if l2_open {
                                    cx >= l && cx <= r && cy >= t && cy <= b
                                } else {
                                    // When only Level 1 is open, only count the visible ~264px card column,
                                    // NOT the invisible transparent 376px air on the other side!
                                    let col_w = (264.0 * scale).round() as i32;
                                    let (vl, vr) = if side_right {
                                        ((r - col_w).max(l), r)
                                    } else {
                                        (l, (l + col_w).min(r))
                                    };
                                    cx >= vl && cx <= vr && cy >= t && cy <= b
                                }
                            })
                            .unwrap_or(false);
                        let in_orb = app
                            .get_webview_window("pill")
                            .and_then(|p| p.hwnd().ok())
                            .and_then(|h| get_window_rect_raw(h.0 as isize))
                            .map(|(l, t, r, b)| {
                                let ox = (l + r) / 2;
                                let oy = (t + b) / 2;
                                let rad = (30.0 * scale).round() as i32;
                                (cx - ox).abs() <= rad && (cy - oy).abs() <= rad
                            })
                            .unwrap_or(false);

                        if in_flyout || in_orb {
                            flyout_outside_since = None;
                            flyout_close_sent = false;
                        } else {
                            let since = *flyout_outside_since.get_or_insert_with(Instant::now);
                            if since.elapsed() >= Duration::from_millis(3000) && !flyout_close_sent
                            {
                                flyout_close_sent = true;
                                let _ = app.emit("voxduck://flyout-close", ());
                            } else if since.elapsed() >= Duration::from_millis(3300) {
                                flyout_busy.store(false, Ordering::Relaxed);
                                flyout_level2.store(false, Ordering::Relaxed);
                                let _ = flyout.hide();
                                flyout_outside_since = None;
                                flyout_close_sent = false;
                            }
                        }
                    }
                    true
                } else {
                    flyout_outside_since = None;
                    flyout_close_sent = false;
                    false
                }
            } else {
                false
            };

            // Auto-retract main panel back into the orb after 3s with cursor outside the window
            if let Some(main_win) = app.get_webview_window("main") {
                if main_win.is_visible().unwrap_or(false) && engine.get_config().show_pill {
                    if main_busy.load(Ordering::Relaxed) {
                        main_outside_since = None;
                        auto_collapse_sent = false;
                    } else if let (Ok(m_hwnd), Some((cx, cy))) =
                        (main_win.hwnd(), get_cursor_pos())
                    {
                        if let Some((ml, mt, mr, mb)) = get_window_rect_raw(m_hwnd.0 as isize) {
                            let inside = cx >= ml && cx <= mr && cy >= mt && cy <= mb;
                            if inside {
                                main_outside_since = None;
                                auto_collapse_sent = false;
                            } else {
                                let since = *main_outside_since.get_or_insert_with(Instant::now);
                                if since.elapsed() >= Duration::from_millis(3000)
                                    && !auto_collapse_sent
                                {
                                    auto_collapse_sent = true;
                                    let _ = app.emit("voxduck://auto-collapse", ());
                                } else if since.elapsed() >= Duration::from_millis(3450) {
                                    // Safety fallback in case webview didn't hide itself
                                    let _ = main_win.hide();
                                    if let Some(pill) = app.get_webview_window("pill") {
                                        let _ = pill.show();
                                    }
                                    main_outside_since = None;
                                    auto_collapse_sent = false;
                                }
                            }
                        }
                    }
                } else {
                    main_outside_since = None;
                    auto_collapse_sent = false;
                }
            }

            let Some(pill) = app.get_webview_window("pill") else {
                continue;
            };
            let cfg = engine.get_config();
            if !cfg.show_pill || !pill.is_visible().unwrap_or(false) {
                was_visible = false;
                continue;
            }
            let Ok(hwnd) = pill.hwnd() else {
                continue;
            };
            let Some((left, top, right, bottom)) = get_window_rect_raw(hwnd.0 as isize) else {
                continue;
            };
            let (sw, sh) = get_primary_screen_size();
            if sw <= 0 || sh <= 0 {
                continue;
            }
            let w = (right - left).max(60);
            let h = (bottom - top).max(60);
            let scale = pill.scale_factor().unwrap_or(1.0);
            // The 48px star sphere is centered horizontally inside the OS window (which Windows
            // widens to SM_CXMINTRACK ~135px). Position relative to the sphere center (w / 2)
            // so the orb never gets pushed off-screen when docked.
            let orb_radius = (24.0 * scale).round() as i32;
            let margin_px = (14.0 * scale).round() as i32;
            // When docked, keep ~30 logical px of the 48px sphere visibly peeking out of the edge.
            let dock_inward = (6.0 * scale).round() as i32;

            let undocked_x = |on_right: bool| -> i32 {
                if on_right {
                    sw - margin_px - orb_radius - w / 2
                } else {
                    margin_px + orb_radius - w / 2
                }
            };
            let docked_x = |on_right: bool| -> i32 {
                if on_right {
                    sw - dock_inward - w / 2
                } else {
                    dock_inward - w / 2
                }
            };

            if !initialized {
                initialized = true;
                was_visible = true;
                let init_y = ((sh as f32) * 0.30).round() as i32;
                let init_x = undocked_x(true);
                let _ = pill.set_position(PhysicalPosition::new(init_x, init_y));
                let _ = app.emit(
                    "voxduck://pill-dock",
                    PillDockPayload {
                        docked: false,
                        side: "right".into(),
                    },
                );
                last_hover = Instant::now();
                continue;
            }

            if !was_visible {
                was_visible = true;
                last_hover = Instant::now();
                if is_docked {
                    is_docked = false;
                    let side_str = if side_right { "right" } else { "left" };
                    let _ = app.emit(
                        "voxduck://pill-dock",
                        PillDockPayload {
                            docked: false,
                            side: side_str.into(),
                        },
                    );
                    let clamped_y = top.clamp(margin_px, (sh - h - margin_px).max(margin_px));
                    animate_pill_x(&pill, left, undocked_x(side_right), clamped_y);
                    continue;
                }
            }

            if pill_dragging.load(Ordering::Relaxed) {
                let center_x = left + w / 2;
                side_right = center_x >= sw / 2;
                is_docked = false;
                last_hover = Instant::now();
                continue;
            }

            let snap = engine.get_snapshot();
            let active_now = snap.in_call || snap.manual_test_duck;
            let Some((cx, cy)) = get_cursor_pos() else {
                continue;
            };

            let orb_cx = left + w / 2;
            let orb_cy = top + h / 2;
            let y_pad = (32.0 * scale).round() as i32;
            let near_y = cy >= orb_cy - orb_radius - y_pad && cy <= orb_cy + orb_radius + y_pad;
            let edge_zone = (46.0 * scale).round() as i32;
            let hover_pad = (30.0 * scale).round() as i32;

            let cursor_near = if is_docked {
                if side_right {
                    cx >= sw - edge_zone && near_y
                } else {
                    cx <= edge_zone && near_y
                }
            } else {
                (cx - orb_cx).abs() <= orb_radius + hover_pad
                    && (cy - orb_cy).abs() <= orb_radius + hover_pad
            };

            if cursor_near || flyout_open || active_now || !cfg.pill_auto_dock {
                last_hover = Instant::now();
                if is_docked {
                    is_docked = false;
                    let side_str = if side_right { "right" } else { "left" };
                    let _ = app.emit(
                        "voxduck://pill-dock",
                        PillDockPayload {
                            docked: false,
                            side: side_str.into(),
                        },
                    );
                    let clamped_y = top.clamp(margin_px, (sh - h - margin_px).max(margin_px));
                    animate_pill_x(&pill, left, undocked_x(side_right), clamped_y);
                }
            } else if !is_docked && last_hover.elapsed() >= Duration::from_millis(1600) {
                let center_x = left + w / 2;
                side_right = center_x >= sw / 2;
                is_docked = true;
                let side_str = if side_right { "right" } else { "left" };
                let clamped_y = top.clamp(margin_px, (sh - h - margin_px).max(margin_px));
                animate_pill_x(&pill, left, docked_x(side_right), clamped_y);
                let _ = app.emit(
                    "voxduck://pill-dock",
                    PillDockPayload {
                        docked: true,
                        side: side_str.into(),
                    },
                );
            }
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let engine = AudioEngine::new();
    let initial_sb_cfg = engine.get_config().soundboard.clone();
    let soundboard = SoundboardController::new(initial_sb_cfg);
    let pill_dragging = Arc::new(AtomicBool::new(false));
    let main_busy = Arc::new(AtomicBool::new(false));
    let flyout_busy = Arc::new(AtomicBool::new(false));
    let flyout_level2 = Arc::new(AtomicBool::new(false));

    let engine_for_setup = engine.clone();
    let sb_for_setup = soundboard.clone();
    let sb_for_exit = soundboard.clone();
    let engine_for_exit = engine.clone();
    let drag_for_setup = pill_dragging.clone();
    let busy_for_setup = main_busy.clone();
    let fbusy_for_setup = flyout_busy.clone();
    let fl2_for_setup = flyout_level2.clone();

    tauri::Builder::default()
        .manage(AppState {
            engine,
            soundboard,
            pill_dragging,
            main_busy,
            flyout_busy,
            flyout_level2,
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            let initial_cfg = engine_for_setup.get_config();

            sync_main_glass(&handle, initial_cfg.clear_glass);

            if let Some(main_win) = handle.get_webview_window("main") {
                let _ = main_win.hide();
            }
            sync_pill_visibility(&handle, initial_cfg.show_pill);

            engine_for_setup.start_background_loop(handle.clone());
            start_pill_dock_loop(
                handle.clone(),
                engine_for_setup.clone(),
                drag_for_setup,
                busy_for_setup,
                fbusy_for_setup,
                fl2_for_setup,
            );
            sb_for_setup.start_hotkey_loop(handle.clone());

            let open_item = MenuItem::with_id(app, "open", "打开主面板", true, None::<&str>)?;
            let sb_item =
                MenuItem::with_id(app, "open_sb", "呼出快捷播放", true, None::<&str>)?;
            let stop_sb_item =
                MenuItem::with_id(app, "stop_sb", "停止播放", true, None::<&str>)?;
            let pill_item =
                MenuItem::with_id(app, "toggle_pill", "显示 / 隐藏星芒球", true, None::<&str>)?;
            let glass_item = MenuItem::with_id(
                app,
                "toggle_glass",
                "切换无色液态玻璃 / 柔雾",
                true,
                None::<&str>,
            )?;
            let pause_item = MenuItem::with_id(
                app,
                "toggle_enable",
                "开启 / 暂停自动配对",
                true,
                None::<&str>,
            )?;
            let test_item =
                MenuItem::with_id(app, "toggle_test", "手动测试连线", true, None::<&str>)?;
            let quit_item =
                MenuItem::with_id(app, "quit", "安全恢复音量并退出", true, None::<&str>)?;

            let menu = Menu::with_items(
                app,
                &[
                    &open_item,
                    &sb_item,
                    &stop_sb_item,
                    &pill_item,
                    &glass_item,
                    &pause_item,
                    &test_item,
                    &quit_item,
                ],
            )?;

            let engine_tray = engine_for_setup.clone();
            let sb_tray = sb_for_setup.clone();
            let mut tray_builder = TrayIconBuilder::with_id("voxduck-tray")
                .menu(&menu)
                .tooltip("VoxDuck — 液态玻璃音频跳线与快捷音板");

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }

            tray_builder
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "open" => expand_from_orb(app.clone(), None),
                    "open_sb" => sb_tray.open_overlay(app),
                    "stop_sb" => sb_tray.stop_playback(app),
                    "toggle_pill" => {
                        let mut cfg = engine_tray.get_config();
                        cfg.show_pill = !cfg.show_pill;
                        if engine_tray.update_config(cfg.clone()).is_ok() {
                            sync_pill_visibility(app, cfg.show_pill);
                        }
                    }
                    "toggle_glass" => {
                        let mut cfg = engine_tray.get_config();
                        cfg.clear_glass = !cfg.clear_glass;
                        if engine_tray.update_config(cfg.clone()).is_ok() {
                            sync_main_glass(app, cfg.clear_glass);
                        }
                    }
                    "toggle_enable" => {
                        let cur = engine_tray.get_config();
                        let _ = engine_tray.set_enabled(!cur.enabled);
                    }
                    "toggle_test" => {
                        engine_tray.toggle_manual_test();
                    }
                    "quit" => {
                        sb_tray.stop_playback(app);
                        sb_tray.stop_mixer();
                        engine_tray.restore_all_sync();
                        app.exit(0);
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        expand_from_orb(tray.app_handle().clone(), None);
                    }
                })
                .build(app)?;

            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                    if let Some(pill) = window.app_handle().get_webview_window("pill") {
                        let _ = pill.show();
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            update_config,
            toggle_enabled,
            toggle_manual_test,
            toggle_clear_glass,
            set_pill_dragging,
            set_main_busy,
            set_flyout_busy,
            set_flyout_level2,
            set_hotkey_paused,
            open_flyout_from_orb,
            close_flyout,
            upsert_pair,
            remove_pair,
            add_pinned_node,
            toggle_ignore_capture_app,
            set_live_app_volume,
            toggle_pill_window,
            get_soundboard_state,
            update_soundboard_config,
            add_sound_path,
            remove_sound_path,
            rescan_soundboard,
            play_sound_file,
            stop_sound_playback,
            select_sound_index,
            open_soundboard_overlay,
            close_soundboard_overlay,
            expand_from_orb,
            collapse_to_orb,
            show_main_window,
            hide_main_window,
        ])
        .build(tauri::generate_context!())
        .expect("error while building VoxDuck")
        .run(move |_app, event| {
            if let tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit = event {
                sb_for_exit.stop_mixer();
                engine_for_exit.restore_all_sync();
            }
        });
}
