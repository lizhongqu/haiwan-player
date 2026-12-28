//! 常用播放偏好持久化：`<便携根目录>/data/settings.txt`（默认在 exe 所在目录下）
//! 多行 `key=value`，兼容旧版只有 `loop=` 的文件；写入采用 tmp + rename 原子替换。
//!
//! 说明：`Settings` 是循环模式、声道模式、字幕位置偏移的唯一数据源（存放在 `st.settings`），
//! 避免 `PlayerState` 与 `Settings` 双份字段互相覆盖。

use std::path::PathBuf;
use std::time::Duration;

use crate::adjust::{apply_channel_mode, apply_sub_pos};
use crate::state::PlayerState;
use crate::store::{app_data_dir, write_atomic};
use crate::util::fmt_speed;
use crate::AppWindow;

pub const SETTINGS_SYNC_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopMode {
    List,
    Single,
    Sequential,
}

impl LoopMode {
    pub fn name(self) -> &'static str {
        match self {
            LoopMode::List => "列表循环",
            LoopMode::Single => "单曲循环",
            LoopMode::Sequential => "顺序播放",
        }
    }

    pub fn next(self) -> Self {
        match self {
            LoopMode::Sequential => LoopMode::List,
            LoopMode::List => LoopMode::Single,
            LoopMode::Single => LoopMode::Sequential,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            LoopMode::List => "list",
            LoopMode::Single => "single",
            LoopMode::Sequential => "seq",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.trim() {
            "list" => LoopMode::List,
            "single" => LoopMode::Single,
            _ => LoopMode::Sequential,
        }
    }
}

pub fn settings_file() -> PathBuf {
    app_data_dir().join("settings.txt")
}

fn parse_bool(v: &str) -> bool {
    matches!(v.trim(), "yes" | "true" | "1")
}

fn fmt_bool(v: bool) -> &'static str {
    if v { "yes" } else { "no" }
}

/// 画面比例规范化：自动写 `"no"`；接近内置档位的浮点值（如 mpv 回读的 1.333333）归一为 `"4:3"` 等标准写法，避免 settings 文件每次重写抖动
fn norm_aspect(v: &str) -> String {
    let v = v.trim();
    if v.is_empty() || v == "no" {
        return "no".into();
    }
    if let Ok(r) = v.parse::<f64>() {
        if !r.is_finite() || r < -1.5 {
            return "no".into();
        }
        const KNOWN: [(&str, f64); 5] = [
            ("16:9", 16.0 / 9.0),
            ("4:3", 4.0 / 3.0),
            ("1.85", 1.85),
            ("2.35", 2.35),
            ("1", 1.0),
        ];
        for (s, ratio) in KNOWN {
            if (r - ratio).abs() < 0.001 {
                return s.to_string();
            }
        }
    }
    v.to_string()
}

fn norm_spdif(v: &str) -> String {
    let v = v.trim();
    if v.is_empty() || v == "no" {
        String::new()
    } else {
        v.to_string()
    }
}

/// 所有需要跨重启恢复的常用调节参数
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub loop_mode: LoopMode,
    pub volume: f64,
    pub muted: bool,
    pub speed: f64,
    pub aspect: String,
    pub sub_scale: f64,
    pub sub_delay: f64,
    pub sub_pos_offset: f32,
    pub audio_delay: f64,
    pub brightness: i64,
    pub contrast: i64,
    pub saturation: i64,
    pub video_rotate: i64,
    pub deinterlace: bool,
    pub channel_mode: String,
    pub audio_spdif: String,
    pub audio_device: String,
    /// 播放列表侧栏是否展开（界面偏好）
    pub playlist_open: bool,
    /// 单窗口模式：双击视频复用已打开的播放器窗口（默认开启）
    pub single_instance: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            loop_mode: LoopMode::Sequential,
            volume: 80.0,
            muted: false,
            speed: 1.0,
            aspect: "no".into(),
            sub_scale: 1.0,
            sub_delay: 0.0,
            sub_pos_offset: 0.0,
            audio_delay: 0.0,
            brightness: 0,
            contrast: 0,
            saturation: 0,
            video_rotate: 0,
            deinterlace: false,
            channel_mode: "auto".into(),
            audio_spdif: String::new(),
            audio_device: "auto".into(),
            playlist_open: false,
            single_instance: true,
        }
    }
}

impl Settings {
    pub fn from_text(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let Some((k, v)) = line.trim().split_once('=') else { continue };
            let v = v.trim();
            match k {
                "loop" => s.loop_mode = LoopMode::from_key(v),
                "volume" => if let Ok(x) = v.parse::<f64>() {
                    if x.is_finite() { s.volume = x.clamp(0.0, 100.0); }
                },
                "muted" => s.muted = parse_bool(v),
                "speed" => if let Ok(x) = v.parse::<f64>() {
                    if x.is_finite() { s.speed = x.clamp(0.25, 8.0); }
                },
                "aspect" => s.aspect = norm_aspect(v),
                "sub_scale" => if let Ok(x) = v.parse::<f64>() {
                    if x.is_finite() { s.sub_scale = x.clamp(0.5, 2.5); }
                },
                "sub_delay" => if let Ok(x) = v.parse::<f64>() {
                    if x.is_finite() { s.sub_delay = x.clamp(-600.0, 600.0); }
                },
                "sub_pos_offset" => if let Ok(x) = v.parse::<f32>() {
                    if x.is_finite() { s.sub_pos_offset = x.clamp(-60.0, 20.0); }
                },
                "audio_delay" => if let Ok(x) = v.parse::<f64>() {
                    if x.is_finite() { s.audio_delay = x.clamp(-10.0, 10.0); }
                },
                "brightness" => if let Ok(x) = v.parse::<i64>() { s.brightness = x.clamp(-100, 100); },
                "contrast" => if let Ok(x) = v.parse::<i64>() { s.contrast = x.clamp(-100, 100); },
                "saturation" => if let Ok(x) = v.parse::<i64>() { s.saturation = x.clamp(-100, 100); },
                "video_rotate" => if let Ok(x) = v.parse::<i64>() { s.video_rotate = x.rem_euclid(360); },
                "deinterlace" => s.deinterlace = parse_bool(v),
                "channel_mode" => if matches!(v, "auto" | "stereo" | "mono" | "left" | "right") {
                    s.channel_mode = v.to_string();
                },
                "audio_spdif" => s.audio_spdif = norm_spdif(v),
                "audio_device" => if !v.is_empty() { s.audio_device = v.to_string(); },
                "playlist_open" => s.playlist_open = parse_bool(v),
                "single_instance" => s.single_instance = parse_bool(v),
                _ => {}
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        let loop_key = self.loop_mode.key();
        format!(
            "loop={loop_key}\n\
             volume={:.1}\n\
             muted={}\n\
             speed={:.3}\n\
             aspect={}\n\
             sub_scale={:.2}\n\
             sub_delay={:.3}\n\
             sub_pos_offset={:.1}\n\
             audio_delay={:.3}\n\
             brightness={}\n\
             contrast={}\n\
             saturation={}\n\
             video_rotate={}\n\
             deinterlace={}\n\
             channel_mode={}\n\
             audio_spdif={}\n\
             audio_device={}\n\
             playlist_open={}\n\
             single_instance={}\n",
            self.volume, fmt_bool(self.muted), self.speed, self.aspect,
            self.sub_scale, self.sub_delay, self.sub_pos_offset, self.audio_delay,
            self.brightness, self.contrast, self.saturation, self.video_rotate,
            fmt_bool(self.deinterlace), self.channel_mode, self.audio_spdif, self.audio_device,
            fmt_bool(self.playlist_open), fmt_bool(self.single_instance),
        )
    }

    pub fn load() -> Self {
        let Ok(text) = std::fs::read_to_string(settings_file()) else {
            return Self::default();
        };
        Self::from_text(&text)
    }

    pub fn save(&self) {
        if let Err(e) = write_atomic(&settings_file(), &self.to_text()) {
            eprintln!("保存设置失败（{}）：{e}", settings_file().display());
        }
    }
}

/// 启动时把持久化的偏好一次性下发给 mpv，并同步界面音量/静音/倍速
pub fn apply_settings(app: &AppWindow, st: &mut PlayerState) {
    let cfg = st.settings.clone();
    let Some(mpv) = st.mpv.as_ref() else { return };
    let _ = mpv.set_volume(cfg.volume);
    let _ = mpv.set_mute(cfg.muted);
    let _ = mpv.set_speed(cfg.speed);
    let _ = mpv.set_prop_str("video-aspect-override", &cfg.aspect);
    let _ = mpv.set_prop_str("sub-scale", &format!("{:.2}", cfg.sub_scale));
    let _ = mpv.set_prop_str("sub-delay", &format!("{:.3}", cfg.sub_delay));
    let _ = mpv.set_prop_str("audio-delay", &format!("{:.3}", cfg.audio_delay));
    let _ = mpv.set_prop_str("brightness", &cfg.brightness.to_string());
    let _ = mpv.set_prop_str("contrast", &cfg.contrast.to_string());
    let _ = mpv.set_prop_str("saturation", &cfg.saturation.to_string());
    let _ = mpv.set_prop_str("video-rotate", &cfg.video_rotate.to_string());
    let _ = mpv.set_prop_str("deinterlace", fmt_bool(cfg.deinterlace));
    let _ = mpv.set_prop_str("audio-spdif", &cfg.audio_spdif);
    let _ = mpv.set_prop_str("audio-device", &cfg.audio_device);
    apply_channel_mode(st, &cfg.channel_mode);
    apply_sub_pos(st);

    app.set_volume(cfg.volume as f32);
    app.set_muted(cfg.muted);
    app.set_speed(cfg.speed as f32);
    app.set_speed_text(fmt_speed(cfg.speed).into());
    st.muted = cfg.muted;
    st.playlist_open = cfg.playlist_open;
    app.set_playlist_open(cfg.playlist_open);
}

/// 从 mpv 与 PlayerState 回读当前所有偏好；有变化时落盘。
/// 放在 tick 里定期调用，这样任何菜单、快捷键或滑块改的参数都会自动保存，无需逐处埋点。
pub fn sync_settings(st: &mut PlayerState) {
    let Some(mpv) = st.mpv.as_ref() else { return };
    let mut cfg = st.settings.clone();
    if let Some(v) = mpv.volume() { cfg.volume = (v as f64).clamp(0.0, 100.0); }
    if let Some(v) = mpv.mute() { cfg.muted = v; }
    if let Some(v) = mpv.speed() { cfg.speed = (v as f64).clamp(0.25, 8.0); }
    if let Some(v) = mpv.prop_str("video-aspect-override") { cfg.aspect = norm_aspect(&v); }
    if let Some(v) = mpv.prop_f64("sub-scale") { cfg.sub_scale = v.clamp(0.5, 2.5); }
    if let Some(v) = mpv.prop_f64("sub-delay") { cfg.sub_delay = v.clamp(-600.0, 600.0); }
    if let Some(v) = mpv.prop_f64("audio-delay") { cfg.audio_delay = v.clamp(-10.0, 10.0); }
    if let Some(v) = mpv.prop_i64("brightness") { cfg.brightness = v.clamp(-100, 100); }
    if let Some(v) = mpv.prop_i64("contrast") { cfg.contrast = v.clamp(-100, 100); }
    if let Some(v) = mpv.prop_i64("saturation") { cfg.saturation = v.clamp(-100, 100); }
    if let Some(v) = mpv.prop_i64("video-rotate") { cfg.video_rotate = v.rem_euclid(360); }
    if let Some(v) = mpv.prop_bool("deinterlace") { cfg.deinterlace = v; }
    if let Some(v) = mpv.prop_str("audio-spdif") { cfg.audio_spdif = norm_spdif(&v); }
    if let Some(v) = mpv.prop_str("audio-device") {
        if !v.trim().is_empty() { cfg.audio_device = v.trim().to_string(); }
    }

    if cfg != st.settings {
        st.settings = cfg;
        st.settings.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip() {
        let mut s = Settings::default();
        s.loop_mode = LoopMode::Single;
        s.volume = 63.5;
        s.muted = true;
        s.speed = 1.25;
        s.aspect = "4:3".into();
        s.sub_scale = 1.3;
        s.sub_delay = -0.5;
        s.sub_pos_offset = -8.0;
        s.audio_delay = 0.2;
        s.brightness = 15;
        s.contrast = -10;
        s.saturation = 20;
        s.video_rotate = 90;
        s.deinterlace = true;
        s.channel_mode = "left".into();
        s.audio_spdif = "ac3,eac3,dts".into();
        s.audio_device = "wasapi/xxx".into();
        s.playlist_open = true;
        s.single_instance = false;
        let text = s.to_text();
        assert_eq!(Settings::from_text(&text), s);
    }

    #[test]
    fn legacy_loop_only() {
        let s = Settings::from_text("loop=list\n");
        assert_eq!(s.loop_mode, LoopMode::List);
        assert_eq!(s.volume, 80.0);
        assert_eq!(s.speed, 1.0);
        assert!(!s.muted);
        assert!(s.single_instance);
    }

    #[test]
    fn bad_values_ignored() {
        let s = Settings::from_text("volume=abc\nspeed=999\nvideo_rotate=450\naspect=-2\n");
        assert_eq!(s.volume, 80.0);
        assert_eq!(s.speed, 8.0);
        assert_eq!(s.video_rotate, 90);
        assert_eq!(s.aspect, "no");
    }

    #[test]
    fn loop_mode_cycle_matches_original_order() {
        assert_eq!(LoopMode::Sequential.next(), LoopMode::List);
        assert_eq!(LoopMode::List.next(), LoopMode::Single);
        assert_eq!(LoopMode::Single.next(), LoopMode::Sequential);
        for m in [LoopMode::List, LoopMode::Single, LoopMode::Sequential] {
            assert_eq!(LoopMode::from_key(m.key()), m);
        }
    }

    #[test]
    fn aspect_canonicalizes_mpv_readback() {
        assert_eq!(norm_aspect("1.333333"), "4:3");
        assert_eq!(norm_aspect("1.777778"), "16:9");
        assert_eq!(norm_aspect("1.85"), "1.85");
        assert_eq!(norm_aspect("1"), "1");
        assert_eq!(norm_aspect("-2.0"), "no");
        assert_eq!(norm_aspect("no"), "no");
        // 菜单写入的字符串形式再经 mpv 浮点回读仍应保持不变
        for s in ["no", "16:9", "4:3", "1.85", "2.35", "1"] {
            assert_eq!(norm_aspect(s), s);
        }
        assert_eq!(norm_aspect("1.333333"), norm_aspect("4:3"));
    }
}
