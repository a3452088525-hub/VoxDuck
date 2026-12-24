export type DuckAction = "duck" | "mute";
export type SourceChannel = "mic" | "speaker";

export interface SystemTheme {
  is_dark: boolean;
  accent_hex: string;
  accent_r: number;
  accent_g: number;
  accent_b: number;
}

export interface DuckPair {
  id: string;
  source_channel: SourceChannel;
  source_process: string;
  target_process: string;
  enabled: boolean;
  action: DuckAction;
  target_volume: number;
}

export interface SoundItem {
  id: string;
  name: string;
  path: string;
  ext: string;
}

export interface AudioOutputDevice {
  name: string;
  is_default: boolean;
  is_virtual: boolean;
}

export interface AudioInputDevice {
  name: string;
  is_default: boolean;
  is_virtual: boolean;
}

export interface MicMixerConfig {
  enabled: boolean;
  input_device: string;
  gain: number;
}

export interface MicMixerStatus {
  running: boolean;
  active_input: string | null;
  active_output: string | null;
  last_error: string | null;
}

export interface SoundboardConfig {
  hotkey_enabled: boolean;
  hotkey: string;
  output_device: string;
  monitor_enabled: boolean;
  monitor_device: string;
  volume: number;
  scan_dirs: string[];
  extra_files: string[];
  mic_mixer: MicMixerConfig;
}

export interface SoundboardStatePayload {
  open: boolean;
  selected_index: number;
  playing_path: string | null;
  items: SoundItem[];
  devices: AudioOutputDevice[];
  input_devices: AudioInputDevice[];
  mixer_status: MicMixerStatus;
  config: SoundboardConfig;
  hotkey_ok: boolean;
  last_error: string | null;
}

export interface AppConfig {
  schema_version: number;
  enabled: boolean;
  fade_duration_ms: number;
  restore_delay_ms: number;
  show_pill: boolean;
  clear_glass: boolean;
  pill_auto_dock: boolean;
  ignored_capture_apps: string[];
  pinned_sources: string[];
  pinned_speaker_sources: string[];
  pinned_targets: string[];
  pairs: DuckPair[];
  soundboard: SoundboardConfig;
}

export interface CaptureSessionInfo {
  process_name: string;
  display_name: string;
  pid: number;
  ignored: boolean;
}

export interface PlaybackAppInfo {
  process_name: string;
  display_name: string;
  pids: number[];
  volume: number;
  muted: boolean;
  active: boolean;
  peak: number;
}

export interface DuckedAppSummary {
  process_name: string;
  display_name: string;
  original_volume: number;
  current_volume: number;
  muted: boolean;
}

export interface EngineSnapshot {
  config: AppConfig;
  theme: SystemTheme;
  in_call: boolean;
  manual_test_duck: boolean;
  is_ducking: boolean;
  pending_restore_ms: number | null;
  active_call_apps: CaptureSessionInfo[];
  active_speaker_apps: string[];
  ignored_capture_apps_live: CaptureSessionInfo[];
  playback_apps: PlaybackAppInfo[];
  ducked_apps: DuckedAppSummary[];
  active_pair_ids: string[];
}
