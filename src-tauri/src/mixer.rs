use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, StreamConfig};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Serialize)]
pub struct AudioInputDevice {
    pub name: String,
    pub is_default: bool,
    pub is_virtual: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MicMixerConfig {
    /// Bridge real microphone -> virtual cable output so voice + soundboard mix seamlessly
    pub enabled: bool,
    /// Input mic device name (empty = system default physical mic)
    pub input_device: String,
    /// Mic gain 0.0 ..= 2.0 (1.0 = 100%)
    pub gain: f32,
}

impl Default for MicMixerConfig {
    fn default() -> Self {
        let devs = list_input_devices();
        let default_real = devs
            .iter()
            .find(|d| d.is_default && !d.is_virtual)
            .or_else(|| devs.iter().find(|d| !d.is_virtual))
            .map(|d| d.name.clone())
            .unwrap_or_default();
        Self {
            enabled: false,
            input_device: default_real,
            gain: 1.0,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MicMixerStatus {
    pub running: bool,
    pub active_input: Option<String>,
    pub active_output: Option<String>,
    pub last_error: Option<String>,
}

pub fn list_input_devices() -> Vec<AudioInputDevice> {
    // Always enumerate cpal WASAPI on a fresh MTA worker thread + catch_unwind so an STA
    // caller thread (e.g. Tauri UI/command thread) never triggers RPC_E_CHANGED_MODE panic.
    let handle = thread::spawn(|| {
        std::panic::catch_unwind(|| {
            let host = cpal::default_host();
            let default_name = host
                .default_input_device()
                .and_then(|d| d.name().ok())
                .unwrap_or_default();

            let mut result = Vec::new();
            if let Ok(devs) = host.input_devices() {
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
                        result.push(AudioInputDevice {
                            name,
                            is_default,
                            is_virtual,
                        });
                    }
                }
            }
            // Prefer real hardware mics first, then default, then alphabetical
            result.sort_by(|a, b| {
                a.is_virtual
                    .cmp(&b.is_virtual)
                    .then_with(|| b.is_default.cmp(&a.is_default))
                    .then_with(|| a.name.cmp(&b.name))
            });
            result
        })
        .unwrap_or_default()
    });
    handle.join().unwrap_or_default()
}

struct MixerHandle {
    stop_flag: Arc<AtomicBool>,
    gain_bits: Arc<Mutex<f32>>,
}

struct MixerInner {
    running: bool,
    active_input: Option<String>,
    active_output: Option<String>,
    last_error: Option<String>,
    handle: Option<MixerHandle>,
}

#[derive(Clone)]
pub struct MicMixerController {
    inner: Arc<Mutex<MixerInner>>,
}

impl MicMixerController {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(MixerInner {
                running: false,
                active_input: None,
                active_output: None,
                last_error: None,
                handle: None,
            })),
        }
    }

    pub fn get_status(&self) -> MicMixerStatus {
        let g = self.inner.lock().unwrap();
        MicMixerStatus {
            running: g.running,
            active_input: g.active_input.clone(),
            active_output: g.active_output.clone(),
            last_error: g.last_error.clone(),
        }
    }

    pub fn stop(&self) {
        let mut g = self.inner.lock().unwrap();
        if let Some(h) = g.handle.take() {
            h.stop_flag.store(true, Ordering::Relaxed);
        }
        g.running = false;
        g.active_input = None;
        g.active_output = None;
    }

    /// Synchronize live mic passthrough stream with current config + target virtual output device.
    pub fn sync(&self, cfg: &MicMixerConfig, output_device: &str) {
        if !cfg.enabled {
            let mut g = self.inner.lock().unwrap();
            if let Some(h) = g.handle.take() {
                h.stop_flag.store(true, Ordering::Relaxed);
            }
            g.running = false;
            g.active_input = None;
            g.active_output = None;
            g.last_error = None;
            return;
        }

        // Fast path: already running with the exact same devices -> just update gain live
        {
            let g = self.inner.lock().unwrap();
            if g.running
                && g.active_input.as_deref().unwrap_or("") == cfg.input_device
                && g.active_output.as_deref().unwrap_or("") == output_device
            {
                if let Some(ref h) = g.handle {
                    *h.gain_bits.lock().unwrap() = cfg.gain.clamp(0.0, 2.0);
                    return;
                }
            }
        }

        // Restart bridge with new devices
        self.stop();

        let in_low = cfg.input_device.to_ascii_lowercase();
        let out_low = output_device.to_ascii_lowercase();
        if output_device.trim().is_empty() {
            let mut g = self.inner.lock().unwrap();
            g.last_error = Some("请先在「主输出」选择一个虚拟声卡（如 CABLE Input）".into());
            return;
        }
        if (in_low.contains("cable output") && out_low.contains("cable input"))
            || (in_low.contains("mixline") && out_low.contains("mixline"))
        {
            let mut g = self.inner.lock().unwrap();
            g.last_error = Some("不能将同一虚拟声卡自环回，请选择你的真实物理麦克风".into());
            return;
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let gain_bits = Arc::new(Mutex::new(cfg.gain.clamp(0.0, 2.0)));

        {
            let mut g = self.inner.lock().unwrap();
            g.running = true;
            g.active_input = Some(cfg.input_device.clone());
            g.active_output = Some(output_device.to_string());
            g.last_error = None;
            g.handle = Some(MixerHandle {
                stop_flag: stop_flag.clone(),
                gain_bits: gain_bits.clone(),
            });
        }

        let in_name = cfg.input_device.clone();
        let out_name = output_device.to_string();
        let ctrl = self.clone();

        thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_bridge(&in_name, &out_name, &stop_flag, &gain_bits)
            }));
            let res = match outcome {
                Ok(r) => r,
                Err(_) => Err("麦内混音音频线程异常，已安全拦截并停止".into()),
            };
            if let Err(err) = res {
                let mut g = ctrl.inner.lock().unwrap_or_else(|e| e.into_inner());
                g.running = false;
                g.last_error = Some(err);
            } else {
                let mut g = ctrl.inner.lock().unwrap_or_else(|e| e.into_inner());
                if g.active_input.as_deref() == Some(in_name.as_str())
                    && g.active_output.as_deref() == Some(out_name.as_str())
                {
                    g.running = false;
                }
            }
        });
    }
}

fn find_input_device(name: &str) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if name.trim().is_empty() {
        return host
            .default_input_device()
            .ok_or_else(|| "未找到默认麦克风设备".into());
    }
    if let Ok(devs) = host.input_devices() {
        for d in devs {
            if let Ok(n) = d.name() {
                if n == name || n.eq_ignore_ascii_case(name) {
                    return Ok(d);
                }
            }
        }
    }
    Err(format!("找不到麦克风设备: {name}"))
}

fn find_output_device(name: &str) -> Result<cpal::Device, String> {
    let host = cpal::default_host();
    if let Ok(devs) = host.output_devices() {
        for d in devs {
            if let Ok(n) = d.name() {
                if n == name || n.eq_ignore_ascii_case(name) {
                    return Ok(d);
                }
            }
        }
    }
    let low = name.to_ascii_lowercase();
    if let Ok(devs) = host.output_devices() {
        for d in devs {
            if let Ok(n) = d.name() {
                if n.to_ascii_lowercase().contains(&low) {
                    return Ok(d);
                }
            }
        }
    }
    Err(format!("找不到输出声卡: {name}"))
}

fn run_bridge(
    in_name: &str,
    out_name: &str,
    stop_flag: &Arc<AtomicBool>,
    gain_bits: &Arc<Mutex<f32>>,
) -> Result<(), String> {
    let in_dev = find_input_device(in_name)?;
    let out_dev = find_output_device(out_name)?;

    let in_cfg_supported = in_dev
        .default_input_config()
        .map_err(|e| format!("无法读取麦克风格式: {e}"))?;
    let out_cfg_supported = out_dev
        .default_output_config()
        .map_err(|e| format!("无法读取虚拟声卡格式: {e}"))?;

    let in_rate = in_cfg_supported.sample_rate().0 as f64;
    let out_rate = out_cfg_supported.sample_rate().0 as f64;
    let in_ch = in_cfg_supported.channels() as usize;
    let out_ch = out_cfg_supported.channels() as usize;
    let ratio = in_rate / out_rate;

    // Mono f32 ring buffer (~120ms max cap to prevent latency drift)
    let max_buf = (in_rate * 0.12) as usize;
    let ring: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::with_capacity(max_buf)));
    let ring_in = ring.clone();
    let ring_out = ring.clone();
    let gain_out = gain_bits.clone();

    let in_stream_cfg: StreamConfig = in_cfg_supported.clone().into();
    let out_stream_cfg: StreamConfig = out_cfg_supported.clone().into();

    let push_mono = move |samples: &[f32]| {
        if let Ok(mut q) = ring_in.lock() {
            for frame in samples.chunks(in_ch.max(1)) {
                let mono = frame.iter().copied().sum::<f32>() / (frame.len().max(1) as f32);
                q.push_back(mono);
            }
            while q.len() > max_buf {
                q.pop_front();
            }
        }
    };

    let err_fn = |err| {
        eprintln!("mic mixer stream error: {err}");
    };

    let in_stream = match in_cfg_supported.sample_format() {
        SampleFormat::F32 => in_dev
            .build_input_stream(
                &in_stream_cfg,
                move |data: &[f32], _| push_mono(data),
                err_fn,
                None,
            )
            .map_err(|e| format!("打开麦克风采集失败: {e}"))?,
        SampleFormat::I16 => in_dev
            .build_input_stream(
                &in_stream_cfg,
                move |data: &[i16], _| {
                    let f: Vec<f32> = data.iter().map(|&s| s as f32 / 32768.0).collect();
                    push_mono(&f);
                },
                err_fn,
                None,
            )
            .map_err(|e| format!("打开麦克风采集失败: {e}"))?,
        SampleFormat::U16 => in_dev
            .build_input_stream(
                &in_stream_cfg,
                move |data: &[u16], _| {
                    let f: Vec<f32> = data
                        .iter()
                        .map(|&s| (s as f32 / 32768.0) - 1.0)
                        .collect();
                    push_mono(&f);
                },
                err_fn,
                None,
            )
            .map_err(|e| format!("打开麦克风采集失败: {e}"))?,
        fmt => return Err(format!("不支持的麦克风采样格式: {fmt:?}")),
    };

    let mut frac_pos: f64 = 0.0;
    let mut last_sample: f32 = 0.0;

    let mut fill_out = move |out_frames: usize| -> Vec<f32> {
        let gain = *gain_out.lock().unwrap();
        let mut mono_out = vec![0.0f32; out_frames];
        if let Ok(mut q) = ring_out.lock() {
            for slot in &mut mono_out {
                if (ratio - 1.0).abs() < 0.001 {
                    if let Some(s) = q.pop_front() {
                        last_sample = s;
                        *slot = (s * gain).tanh();
                    } else {
                        last_sample *= 0.92;
                        *slot = (last_sample * gain).tanh();
                    }
                } else {
                    // Simple linear resampling across mismatched sample rates (e.g. 44.1k <-> 48k)
                    while frac_pos >= 1.0 {
                        if let Some(s) = q.pop_front() {
                            last_sample = s;
                        }
                        frac_pos -= 1.0;
                    }
                    let next = q.front().copied().unwrap_or(last_sample);
                    let interp = last_sample + (next - last_sample) * (frac_pos as f32);
                    *slot = (interp * gain).tanh();
                    frac_pos += ratio;
                }
            }
        }
        mono_out
    };

    let out_stream = match out_cfg_supported.sample_format() {
        SampleFormat::F32 => out_dev
            .build_output_stream(
                &out_stream_cfg,
                move |data: &mut [f32], _| {
                    let frames = data.len() / out_ch.max(1);
                    let mono = fill_out(frames);
                    for (i, frame) in data.chunks_mut(out_ch.max(1)).enumerate() {
                        let s = mono.get(i).copied().unwrap_or(0.0);
                        for ch in frame.iter_mut() {
                            *ch = s;
                        }
                    }
                },
                err_fn,
                None,
            )
            .map_err(|e| format!("打开虚拟声卡输出失败: {e}"))?,
        SampleFormat::I16 => out_dev
            .build_output_stream(
                &out_stream_cfg,
                move |data: &mut [i16], _| {
                    let frames = data.len() / out_ch.max(1);
                    let mono = fill_out(frames);
                    for (i, frame) in data.chunks_mut(out_ch.max(1)).enumerate() {
                        let s = (mono.get(i).copied().unwrap_or(0.0).clamp(-1.0, 1.0) * 32767.0)
                            as i16;
                        for ch in frame.iter_mut() {
                            *ch = s;
                        }
                    }
                },
                err_fn,
                None,
            )
            .map_err(|e| format!("打开虚拟声卡输出失败: {e}"))?,
        fmt => return Err(format!("不支持的虚拟声卡输出格式: {fmt:?}")),
    };

    in_stream
        .play()
        .map_err(|e| format!("启动麦克风采集失败: {e}"))?;
    out_stream
        .play()
        .map_err(|e| format!("启动虚拟声卡输出失败: {e}"))?;

    while !stop_flag.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(40));
    }
    drop(in_stream);
    drop(out_stream);
    Ok(())
}
