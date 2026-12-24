use crate::audio::{
    friendly_app_label, scan_active_capture_sessions, scan_playback_apps, set_app_audio,
    CaptureSessionInfo, PlaybackAppInfo,
};
use crate::config::{load_config, save_config, AppConfig, DuckAction, SourceChannel};
use crate::theme::{read_system_theme, SystemTheme};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone)]
struct SavedAppState {
    original_volume: f32,
    original_muted: bool,
    applied_volume: f32,
    applied_muted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DuckedAppSummary {
    pub process_name: String,
    pub display_name: String,
    pub original_volume: f32,
    pub current_volume: f32,
    pub muted: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineSnapshot {
    pub config: AppConfig,
    pub theme: SystemTheme,
    pub in_call: bool,
    pub manual_test_duck: bool,
    pub is_ducking: bool,
    pub pending_restore_ms: Option<u64>,
    pub active_call_apps: Vec<CaptureSessionInfo>,
    pub active_speaker_apps: Vec<String>,
    pub ignored_capture_apps_live: Vec<CaptureSessionInfo>,
    pub playback_apps: Vec<PlaybackAppInfo>,
    pub ducked_apps: Vec<DuckedAppSummary>,
    pub active_pair_ids: Vec<String>,
}

struct EngineInner {
    config: AppConfig,
    manual_test_duck: bool,
    call_ended_at: Option<Instant>,
    speaker_last_sound: HashMap<String, Instant>,
    ducked: HashMap<String, SavedAppState>,
    last_snapshot: Option<EngineSnapshot>,
}

#[derive(Clone)]
pub struct AudioEngine {
    inner: Arc<Mutex<EngineInner>>,
}

impl AudioEngine {
    pub fn new() -> Self {
        let cfg = load_config();
        Self {
            inner: Arc::new(Mutex::new(EngineInner {
                config: cfg,
                manual_test_duck: false,
                call_ended_at: None,
                speaker_last_sound: HashMap::new(),
                ducked: HashMap::new(),
                last_snapshot: None,
            })),
        }
    }

    pub fn get_config(&self) -> AppConfig {
        self.inner.lock().unwrap().config.clone()
    }

    pub fn update_config(&self, new_cfg: AppConfig) -> Result<AppConfig, String> {
        save_config(&new_cfg)?;
        let should_restore = !new_cfg.enabled;
        let saved_to_restore: Vec<(String, SavedAppState)> = {
            let mut g = self.inner.lock().unwrap();
            g.config = new_cfg.clone();
            if should_restore {
                g.manual_test_duck = false;
                g.call_ended_at = None;
                g.ducked.drain().collect()
            } else {
                vec![]
            }
        };

        if !saved_to_restore.is_empty() {
            fade_restore_batch(&saved_to_restore, new_cfg.fade_duration_ms);
        }
        Ok(new_cfg)
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<AppConfig, String> {
        let mut cfg = self.get_config();
        cfg.enabled = enabled;
        self.update_config(cfg)
    }

    pub fn toggle_manual_test(&self) -> bool {
        let mut g = self.inner.lock().unwrap();
        g.manual_test_duck = !g.manual_test_duck;
        if g.manual_test_duck {
            g.call_ended_at = None;
        }
        g.manual_test_duck
    }

    pub fn get_snapshot(&self) -> EngineSnapshot {
        if let Some(snap) = self.inner.lock().unwrap().last_snapshot.clone() {
            return snap;
        }
        self.tick_once()
    }

    pub fn restore_all_sync(&self) {
        let (items, fade_ms) = {
            let mut g = self.inner.lock().unwrap();
            g.manual_test_duck = false;
            g.call_ended_at = None;
            let fade = g.config.fade_duration_ms.min(250);
            (g.ducked.drain().collect::<Vec<_>>(), fade)
        };
        if !items.is_empty() {
            fade_restore_batch(&items, fade_ms);
        }
    }

    pub fn start_background_loop(&self, app: AppHandle) {
        let engine = self.clone();
        thread::spawn(move || loop {
            let snap = engine.tick_once();
            let _ = app.emit("voxduck://state", &snap);
            thread::sleep(Duration::from_millis(360));
        });
    }

    pub fn tick_once(&self) -> EngineSnapshot {
        let (cfg, manual_test) = {
            let g = self.inner.lock().unwrap();
            (g.config.clone(), g.manual_test_duck)
        };

        let capture_all = scan_active_capture_sessions(&cfg.ignored_capture_apps);
        let active_call_apps: Vec<CaptureSessionInfo> = capture_all
            .iter()
            .filter(|c| !c.ignored)
            .cloned()
            .collect();
        let ignored_capture_apps_live: Vec<CaptureSessionInfo> = capture_all
            .iter()
            .filter(|c| c.ignored)
            .cloned()
            .collect();

        let in_call = !active_call_apps.is_empty();
        let playback_apps = scan_playback_apps();

        let call_process_set: HashSet<String> = active_call_apps
            .iter()
            .map(|c| c.process_name.to_ascii_lowercase())
            .collect();

        // Detect apps actively outputting real audio on headphones/speakers (with 1s voice-activity hold
        // so pauses between words don't cause flickering).
        const SPEAKER_PEAK_THRESHOLD: f32 = 0.008;
        const SPEAKER_HOLD: Duration = Duration::from_millis(1000);
        const VOICE_APPS: &[&str] = &[
            "oopz.exe",
            "kook.exe",
            "discord.exe",
            "wechat.exe",
            "weixin.exe",
            "qq.exe",
            "wemeetapp.exe",
            "teams.exe",
            "ms-teams.exe",
            "zoom.exe",
        ];

        let now = Instant::now();
        let active_speaker_set: HashSet<String> = {
            let mut g = self.inner.lock().unwrap();
            for app in &playback_apps {
                if app.active && !app.muted && app.peak > SPEAKER_PEAK_THRESHOLD {
                    g.speaker_last_sound
                        .insert(app.process_name.to_ascii_lowercase(), now);
                }
            }
            g.speaker_last_sound
                .retain(|_, t| now.saturating_duration_since(*t) <= SPEAKER_HOLD);
            g.speaker_last_sound.keys().cloned().collect()
        };

        let any_voice_speaker_live = active_speaker_set.iter().any(|p| {
            VOICE_APPS.contains(&p.as_str())
                || cfg
                    .pinned_speaker_sources
                    .iter()
                    .any(|s| s != "*" && s.eq_ignore_ascii_case(p))
        });

        let mut active_speaker_apps: Vec<String> = active_speaker_set.iter().cloned().collect();
        active_speaker_apps.sort();

        // Evaluate point-to-point pairs
        let mut active_pair_ids: Vec<String> = Vec::new();
        let mut desired_targets: HashMap<String, (f32, bool)> = HashMap::new();

        if cfg.enabled || manual_test {
            for pair in &cfg.pairs {
                if !pair.enabled {
                    continue;
                }
                let src = pair.source_process.to_ascii_lowercase();
                let tgt = pair.target_process.to_ascii_lowercase();

                // Never duck a process that is currently in a mic call
                if call_process_set.contains(&tgt) {
                    continue;
                }

                let triggered = if manual_test {
                    true
                } else if !cfg.enabled {
                    false
                } else {
                    match pair.source_channel {
                        SourceChannel::Mic => {
                            if src == "*" {
                                in_call
                            } else {
                                call_process_set.contains(&src)
                            }
                        }
                        SourceChannel::Speaker => {
                            if src == "*" {
                                any_voice_speaker_live
                            } else {
                                active_speaker_set.contains(&src)
                            }
                        }
                    }
                };

                if !triggered {
                    continue;
                }

                // Pair is triggered; check if target exists in live playback
                let target_live = playback_apps
                    .iter()
                    .any(|p| p.process_name.eq_ignore_ascii_case(&tgt));
                if target_live || manual_test {
                    active_pair_ids.push(pair.id.clone());
                }
                if !target_live {
                    continue;
                }

                let (ratio, want_mute) = match pair.action {
                    DuckAction::Mute => (0.0, true),
                    DuckAction::Duck => (pair.target_volume.clamp(0.0, 1.0), false),
                };

                // If multiple pairs target the same app, pick the strictest (mute > lower ratio)
                desired_targets
                    .entry(tgt)
                    .and_modify(|(cur_r, cur_m)| {
                        if want_mute {
                            *cur_m = true;
                            *cur_r = 0.0;
                        } else if !*cur_m && ratio < *cur_r {
                            *cur_r = ratio;
                        }
                    })
                    .or_insert((ratio, want_mute));
            }
        }

        let has_active_targets = !desired_targets.is_empty();
        let mut pending_restore_ms: Option<u64> = None;
        let mut to_duck: Vec<(String, f32, bool, f32, bool)> = vec![];
        let mut to_restore: Vec<(String, SavedAppState)> = vec![];

        {
            let mut g = self.inner.lock().unwrap();

            if has_active_targets {
                g.call_ended_at = None;

                // Restore apps no longer targeted
                let stale_keys: Vec<String> = g
                    .ducked
                    .keys()
                    .filter(|k| !desired_targets.contains_key(*k))
                    .cloned()
                    .collect();
                for k in stale_keys {
                    if let Some(saved) = g.ducked.remove(&k) {
                        to_restore.push((k, saved));
                    }
                }

                for (key, (ratio, want_mute)) in desired_targets {
                    let Some(live_app) = playback_apps
                        .iter()
                        .find(|p| p.process_name.eq_ignore_ascii_case(&key))
                    else {
                        continue;
                    };

                    if let Some(existing) = g.ducked.get_mut(&key) {
                        let target_vol = if want_mute {
                            existing.original_volume
                        } else {
                            (existing.original_volume * ratio).clamp(0.0, 1.0)
                        };
                        let vol_diff = (existing.applied_volume - target_vol).abs();
                        if vol_diff > 0.02 || existing.applied_muted != want_mute {
                            to_duck.push((
                                key.clone(),
                                live_app.volume,
                                live_app.muted,
                                target_vol,
                                want_mute,
                            ));
                            existing.applied_volume = target_vol;
                            existing.applied_muted = want_mute;
                        }
                    } else {
                        let orig_vol = live_app.volume;
                        let orig_muted = live_app.muted;
                        let target_vol = if want_mute {
                            orig_vol
                        } else {
                            (orig_vol * ratio).clamp(0.0, 1.0)
                        };
                        g.ducked.insert(
                            key.clone(),
                            SavedAppState {
                                original_volume: orig_vol,
                                original_muted: orig_muted,
                                applied_volume: target_vol,
                                applied_muted: want_mute || orig_muted,
                            },
                        );
                        to_duck.push((
                            key,
                            orig_vol,
                            orig_muted,
                            target_vol,
                            want_mute || orig_muted,
                        ));
                    }
                }
            } else if !g.ducked.is_empty() {
                if !cfg.enabled || manual_test {
                    g.call_ended_at = None;
                    to_restore = g.ducked.drain().collect();
                } else {
                    let delay = Duration::from_millis(cfg.restore_delay_ms as u64);
                    let ended_at = *g.call_ended_at.get_or_insert_with(Instant::now);
                    let elapsed = ended_at.elapsed();
                    if elapsed >= delay {
                        g.call_ended_at = None;
                        to_restore = g.ducked.drain().collect();
                    } else {
                        pending_restore_ms = Some((delay - elapsed).as_millis() as u64);
                    }
                }
            } else {
                g.call_ended_at = None;
            }
        }

        if !to_duck.is_empty() {
            fade_duck_batch(&to_duck, cfg.fade_duration_ms);
        }
        if !to_restore.is_empty() {
            fade_restore_batch(&to_restore, cfg.fade_duration_ms);
        }

        let final_playback = if !to_duck.is_empty() || !to_restore.is_empty() {
            scan_playback_apps()
        } else {
            playback_apps
        };

        let mut g = self.inner.lock().unwrap();
        let ducked_apps: Vec<DuckedAppSummary> = g
            .ducked
            .iter()
            .map(|(k, st)| {
                let disp = final_playback
                    .iter()
                    .find(|p| p.process_name.eq_ignore_ascii_case(k))
                    .map(|p| p.display_name.clone())
                    .unwrap_or_else(|| friendly_app_label(k));
                DuckedAppSummary {
                    process_name: k.clone(),
                    display_name: disp,
                    original_volume: st.original_volume,
                    current_volume: st.applied_volume,
                    muted: st.applied_muted,
                }
            })
            .collect();

        let is_ducking = !ducked_apps.is_empty() || !active_pair_ids.is_empty();
        let snap = EngineSnapshot {
            config: g.config.clone(),
            theme: read_system_theme(),
            in_call,
            manual_test_duck: g.manual_test_duck,
            is_ducking,
            pending_restore_ms,
            active_call_apps,
            active_speaker_apps,
            ignored_capture_apps_live,
            playback_apps: final_playback,
            ducked_apps,
            active_pair_ids,
        };
        g.last_snapshot = Some(snap.clone());
        snap
    }
}

fn fade_duck_batch(items: &[(String, f32, bool, f32, bool)], duration_ms: u32) {
    let steps = (duration_ms / 25).clamp(1, 24);
    let sleep_dur = Duration::from_millis((duration_ms / steps).max(10) as u64);

    for step in 1..=steps {
        let t = step as f32 / steps as f32;
        let eased = 1.0 - (1.0 - t).powi(3);
        for (proc_name, from_vol, _from_mute, to_vol, to_mute) in items {
            if *to_mute {
                let target_v = from_vol * (1.0 - eased);
                let _ = set_app_audio(proc_name, Some(target_v), None);
                if step == steps {
                    let _ = set_app_audio(proc_name, Some(*from_vol), Some(true));
                }
            } else {
                let v = from_vol + (to_vol - from_vol) * eased;
                let _ = set_app_audio(proc_name, Some(v), Some(false));
            }
        }
        if step < steps {
            thread::sleep(sleep_dur);
        }
    }
}

fn fade_restore_batch(items: &[(String, SavedAppState)], duration_ms: u32) {
    let steps = (duration_ms / 25).clamp(1, 24);
    let sleep_dur = Duration::from_millis((duration_ms / steps).max(10) as u64);

    for (proc_name, st) in items {
        if st.applied_muted && !st.original_muted {
            let _ = set_app_audio(proc_name, Some(0.0), Some(false));
        }
    }

    for step in 1..=steps {
        let t = step as f32 / steps as f32;
        let eased = 1.0 - (1.0 - t).powi(3);
        for (proc_name, st) in items {
            let start_v = if st.applied_muted && !st.original_muted {
                0.0
            } else {
                st.applied_volume
            };
            let v = start_v + (st.original_volume - start_v) * eased;
            let mute_flag = if step == steps {
                Some(st.original_muted)
            } else {
                None
            };
            let _ = set_app_audio(proc_name, Some(v), mute_flag);
        }
        if step < steps {
            thread::sleep(sleep_dur);
        }
    }
}
