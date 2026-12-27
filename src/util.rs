//! 纯函数格式化与路径工具（不依赖 UI 或 mpv，可独立单测）。

use std::path::PathBuf;

/// 秒数格式化为 mm:ss 或 h:mm:ss（负数按 0 处理）
pub fn fmt_time(secs: f64) -> String {
    let s = if secs.is_finite() {
        secs.max(0.0).floor() as u64
    } else {
        0
    };
    let (h, m, sec) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{sec:02}")
    } else {
        format!("{m:02}:{sec:02}")
    }
}

pub fn fmt_speed(v: f64) -> String {
    format!("{v}x")
}

/// 字节数格式化为 B / KB / MB / GB
pub fn fmt_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// 转成绝对路径（去掉 Windows canonicalize 带来的 \\?\ 前缀）；失败则原样返回
pub fn to_abs(p: PathBuf) -> PathBuf {
    match std::fs::canonicalize(&p) {
        Ok(abs) => {
            let s = abs.to_string_lossy().into_owned();
            match s.strip_prefix(r"\\?\") {
                Some(stripped) => PathBuf::from(stripped),
                None => PathBuf::from(s),
            }
        }
        Err(_) => p,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_format() {
        assert_eq!(fmt_time(0.0), "00:00");
        assert_eq!(fmt_time(-5.0), "00:00");
        assert_eq!(fmt_time(65.9), "01:05");
        assert_eq!(fmt_time(3661.0), "1:01:01");
    }

    #[test]
    fn size_format() {
        assert_eq!(fmt_size(512), "512 B");
        assert_eq!(fmt_size(2048), "2.0 KB");
        assert_eq!(fmt_size(5 * 1024 * 1024), "5.0 MB");
    }
}
