//! mpv 画面 / 音频 / 字幕属性调节（与菜单弹出逻辑解耦，供设置持久化与菜单动作共用）。

use crate::mpv::Mpv;
use crate::state::PlayerState;

pub fn channel_mode_name(m: &str) -> &'static str {
    match m {
        "stereo" => "立体声",
        "mono" => "单声道",
        "left" => "仅左声道",
        "right" => "仅右声道",
        _ => "自动",
    }
}

/// 应用声道模式并记入 settings（左右声道通过带标签滤镜 @chpan 实现）
pub fn apply_channel_mode(st: &mut PlayerState, mode: &str) {
    st.settings.channel_mode = mode.to_string();
    if let Some(mpv) = st.mpv.as_ref() {
        let _ = mpv.cmd(&["af", "remove", "@chpan"]);
        match mode {
            "stereo" => {
                let _ = mpv.set_prop_str("audio-channels", "stereo");
            }
            "mono" => {
                let _ = mpv.set_prop_str("audio-channels", "mono");
            }
            "left" => {
                let _ = mpv.set_prop_str("audio-channels", "stereo");
                let _ = mpv.cmd(&["af", "add", "@chpan:pan=stereo:0=c0:1=c0"]);
            }
            "right" => {
                let _ = mpv.set_prop_str("audio-channels", "stereo");
                let _ = mpv.cmd(&["af", "add", "@chpan:pan=stereo:0=c1:1=c1"]);
            }
            _ => {
                let _ = mpv.set_prop_str("audio-channels", "auto-safe");
            }
        }
    }
}

/// 字幕位置 = 裁剪决定的基准 sub-pos + 用户偏移，夹在 [2, 97]
pub fn sub_pos_value(base: f32, offset: f32) -> f32 {
    (base + offset).clamp(2.0, 97.0)
}

pub fn apply_sub_pos(st: &PlayerState) {
    if let Some(mpv) = st.mpv.as_ref() {
        let sub_pos = sub_pos_value(st.base_sub_pos, st.settings.sub_pos_offset);
        let _ = mpv.set_prop_str("sub-pos", &format!("{sub_pos:.1}"));
    }
}

pub fn current_spdif_mode(mpv: &Mpv) -> u8 {
    let v = mpv.prop_str("audio-spdif").unwrap_or_default();
    let v = v.trim();
    if v.is_empty() || v == "no" {
        0
    } else if v.contains("truehd") || v.contains("dts-hd") {
        2
    } else {
        1
    }
}

pub fn spdif_prop_value(mode: u8) -> &'static str {
    match mode {
        1 => "ac3,eac3,dts",
        2 => "ac3,eac3,dts,dts-hd,truehd",
        _ => "",
    }
}

/// 调整数值型 mpv 属性（带默认值、范围夹取与小数精度），返回写入后的新值
pub fn step_f64_prop(
    mpv: &Mpv,
    name: &str,
    delta: f64,
    default: f64,
    min: f64,
    max: f64,
    decimals: usize,
) -> f64 {
    let cur = mpv.prop_f64(name).unwrap_or(default);
    let next = (cur + delta).clamp(min, max);
    let _ = mpv.set_prop_str(name, &format!("{next:.decimals$}"));
    next
}

pub fn read_eq(mpv: &Mpv, name: &str) -> i64 {
    mpv.prop_i64(name).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sub_pos_clamps_and_spdif_maps() {
        assert_eq!(sub_pos_value(90.0, -4.0), 86.0);
        assert_eq!(sub_pos_value(6.0, -20.0), 2.0);
        assert_eq!(sub_pos_value(96.0, 20.0), 97.0);
        assert_eq!(spdif_prop_value(0), "");
        assert_eq!(spdif_prop_value(1), "ac3,eac3,dts");
        assert_eq!(spdif_prop_value(2), "ac3,eac3,dts,dts-hd,truehd");
    }
}
