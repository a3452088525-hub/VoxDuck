use crate::soundboard::SoundboardConfig;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum DuckAction {
    Duck,
    Mute,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SourceChannel {
    Mic,
    Speaker,
}

fn default_mic_channel() -> SourceChannel {
    SourceChannel::Mic
}

impl SourceChannel {
    pub fn as_str(&self) -> &'static str {
        match self {
            SourceChannel::Mic => "mic",
            SourceChannel::Speaker => "speaker",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuckPair {
    pub id: String,
    /// Trigger channel: mic (own microphone capture) or speaker (remote audio playback)
    #[serde(default = "default_mic_channel")]
    pub source_channel: SourceChannel,
    /// Source call process (lowercase exe name like "oopz.exe", or "*" for any active call)
    pub source_process: String,
    /// Target playback process (lowercase exe name like "cloudmusic.exe")
    pub target_process: String,
    pub enabled: bool,
    pub action: DuckAction,
    /// Relative volume ratio (0.0 ..= 1.0) when action == Duck
    pub target_volume: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub schema_version: u32,
    pub enabled: bool,
    pub fade_duration_ms: u32,
    pub restore_delay_ms: u32,
    pub show_pill: bool,
    #[serde(default = "default_true")]
    pub clear_glass: bool,
    #[serde(default = "default_true")]
    pub pill_auto_dock: bool,
    pub ignored_capture_apps: Vec<String>,
    /// Pinned mic source apps shown even when offline
    pub pinned_sources: Vec<String>,
    /// Pinned headphone/speaker source apps shown even when silent
    #[serde(default = "default_pinned_speaker_sources")]
    pub pinned_speaker_sources: Vec<String>,
    /// Pinned target apps shown even when silent
    pub pinned_targets: Vec<String>,
    /// Point-to-point source -> target ducking cables
    pub pairs: Vec<DuckPair>,
    #[serde(default)]
    pub soundboard: SoundboardConfig,
}

fn default_true() -> bool {
    true
}

fn default_pinned_speaker_sources() -> Vec<String> {
    vec!["oopz.exe".into()]
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema_version: 2,
            enabled: true,
            fade_duration_ms: 420,
            restore_delay_ms: 1800,
            show_pill: true,
            clear_glass: true,
            pill_auto_dock: true,
            ignored_capture_apps: vec![
                "mixline.exe".into(),
                "obs64.exe".into(),
                "obs32.exe".into(),
                "voicemeeter.exe".into(),
                "voicemeeterpro.exe".into(),
                "voicemeeter8.exe".into(),
                "voicemeeter8x64.exe".into(),
                "steelseriessonar.exe".into(),
                "nvcontainer.exe".into(),
                "nvidia share.exe".into(),
                "audiodg.exe".into(),
            ],
            pinned_sources: vec![
                "*".into(),
                "oopz.exe".into(),
                "kook.exe".into(),
                "discord.exe".into(),
                "wechat.exe".into(),
                "wemeetapp.exe".into(),
            ],
            pinned_speaker_sources: default_pinned_speaker_sources(),
            pinned_targets: vec![
                "cloudmusic.exe".into(),
                "qqmusic.exe".into(),
                "spotify.exe".into(),
                "msedge.exe".into(),
                "chrome.exe".into(),
                "potplayermini64.exe".into(),
            ],
            pairs: vec![
                DuckPair {
                    id: "mic:oopz.exe->cloudmusic.exe".into(),
                    source_channel: SourceChannel::Mic,
                    source_process: "oopz.exe".into(),
                    target_process: "cloudmusic.exe".into(),
                    enabled: true,
                    action: DuckAction::Duck,
                    target_volume: 0.20,
                },
                DuckPair {
                    id: "mic:oopz.exe->msedge.exe".into(),
                    source_channel: SourceChannel::Mic,
                    source_process: "oopz.exe".into(),
                    target_process: "msedge.exe".into(),
                    enabled: true,
                    action: DuckAction::Duck,
                    target_volume: 0.25,
                },
                DuckPair {
                    id: "mic:*->spotify.exe".into(),
                    source_channel: SourceChannel::Mic,
                    source_process: "*".into(),
                    target_process: "spotify.exe".into(),
                    enabled: true,
                    action: DuckAction::Duck,
                    target_volume: 0.20,
                },
            ],
            soundboard: SoundboardConfig::default(),
        }
    }
}

pub fn config_path() -> PathBuf {
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("VoxDuck").join("config.json")
}

pub fn load_config() -> AppConfig {
    let path = config_path();
    if let Ok(content) = fs::read_to_string(&path) {
        if let Ok(cfg) = serde_json::from_str::<AppConfig>(&content) {
            if cfg.schema_version >= 2 {
                return cfg;
            }
        }
    }
    let default = AppConfig::default();
    let _ = save_config(&default);
    default
}

pub fn save_config(cfg: &AppConfig) -> Result<(), String> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;
    }
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("Failed to serialize config: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Failed to write config: {e}"))
}
