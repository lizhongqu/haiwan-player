//! 本地持久化：绿色便携目录解析、旧配置一次性迁移、播放列表与历史、原子写入。
//!
//! 默认布局（全部在可执行文件所在目录下，不依赖 APPDATA 或固定盘符）：
//! - `<exe_dir>/data/`     settings.txt、playlist.txt、history.txt
//! - `<exe_dir>/cache/`    磁力下载缓存
//! - `<exe_dir>/screenshots/`  截图
//!
//! 可用环境变量 `HAIWAN_HOME` 指定替代根目录（测试或多实例隔离用）；设置该变量时不执行旧 APPDATA 迁移。

use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::state::{PlayerState, HISTORY_MAX};

/// 便携根目录覆盖环境变量名
pub const HOME_ENV: &str = "HAIWAN_HOME";
/// 旧版本存放配置用的子目录名（位于 %APPDATA% 下）
const LEGACY_DIR_NAME: &str = "haiwan-player";
/// 需要随迁移复制的配置文件
const CONFIG_FILES: [&str; 3] = ["settings.txt", "playlist.txt", "history.txt"];

fn resolve_dir(p: PathBuf) -> PathBuf {
    if p.is_absolute() {
        p
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(p)
    }
}

/// 便携根目录：优先 `HAIWAN_HOME` 环境变量，否则为 exe 所在目录
pub fn app_root_dir() -> PathBuf {
    if let Some(v) = std::env::var_os(HOME_ENV).filter(|s| !s.is_empty()) {
        return resolve_dir(PathBuf::from(v));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// 配置/历史/播放列表目录：`<root>/data`
pub fn app_data_dir() -> PathBuf {
    app_root_dir().join("data")
}

/// 截图目录：`<root>/screenshots`
pub fn screenshots_dir() -> PathBuf {
    app_root_dir().join("screenshots")
}

/// 磁力缓存目录：`<root>/cache`
pub fn cache_dir() -> PathBuf {
    app_root_dir().join("cache")
}

/// 旧版 `%APPDATA%\haiwan-player` 目录（仅用于一次性迁移来源，不再向其写入）
fn legacy_data_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .map(|p| p.join(LEGACY_DIR_NAME))
}

/// 把旧目录中缺失的配置文件复制到新 data 目录（只复制不删除原文件；同名已存在则跳过）。返回迁移的文件数。
pub fn migrate_config_files(data_dir: &Path, legacy_dir: Option<&Path>) -> usize {
    let Some(legacy) = legacy_dir else { return 0 };
    if legacy == data_dir {
        return 0;
    }
    let mut migrated = 0;
    for name in CONFIG_FILES {
        let dst = data_dir.join(name);
        let src = legacy.join(name);
        if dst.exists() || !src.is_file() {
            continue;
        }
        if std::fs::create_dir_all(data_dir).is_ok() && std::fs::copy(&src, &dst).is_ok() {
            migrated += 1;
        }
    }
    migrated
}

/// 启动时调用一次：仅在默认便携模式（未设置 `HAIWAN_HOME`）下从旧 APPDATA 目录做非破坏性迁移
pub fn init_storage() {
    if std::env::var_os(HOME_ENV).is_some_and(|v| !v.is_empty()) {
        return;
    }
    let n = migrate_config_files(&app_data_dir(), legacy_data_dir().as_deref());
    if n > 0 {
        eprintln!("已从旧版 %APPDATA% 目录迁移 {n} 个配置文件到便携 data 目录");
    }
}

/// 先写临时文件再重命名，避免中途断电/退出留下半截文件；临时名带进程号避免多实例互相覆盖。
/// 重命名失败（如杀软短暂占用）时回退直接写入，所有失败均以 Err 返回给调用方。
pub fn write_atomic(path: &Path, content: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let stem = path.file_name().map(|s| s.to_string_lossy()).unwrap_or_default();
    let tmp = path.with_file_name(format!("{stem}.{}.tmp", std::process::id()));
    match std::fs::write(&tmp, content) {
        Ok(()) => {
            if std::fs::rename(&tmp, path).is_err() {
                let fallback = std::fs::write(path, content);
                let _ = std::fs::remove_file(&tmp);
                fallback
            } else {
                Ok(())
            }
        }
        Err(e) => Err(e),
    }
}

/// 播放列表持久化文件位置：`<root>/data/playlist.txt`
pub fn playlist_file() -> PathBuf {
    app_data_dir().join("playlist.txt")
}

/// 读取上次保存的播放列表（只保留仍然存在的本地文件）
pub fn load_saved_playlist() -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(playlist_file()) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .collect()
}

/// 把播放列表写入磁盘（每行一个绝对路径）
pub fn save_playlist(list: &[PathBuf]) {
    let mut out = String::new();
    for p in list {
        out.push_str(&p.to_string_lossy());
        out.push('\n');
    }
    if let Err(e) = write_atomic(&playlist_file(), &out) {
        eprintln!("保存播放列表失败（{}）：{e}", playlist_file().display());
    }
}

pub fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// 一条本地文件播放历史记录
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub path: PathBuf,
    pub pos: f64,
    pub dur: f64,
}

impl HistoryEntry {
    /// 文件行格式：pos\tdur\t路径（路径里可能含 \t 以外的内容，用 splitn(3) 保留）
    pub fn from_line(line: &str) -> Option<Self> {
        let mut parts = line.splitn(3, '\t');
        let pos: f64 = parts.next()?.parse().ok()?;
        let dur: f64 = parts.next()?.parse().ok()?;
        let path = PathBuf::from(parts.next()?);
        if pos.is_finite() && dur.is_finite() && !path.as_os_str().is_empty() {
            Some(Self { path, pos, dur })
        } else {
            None
        }
    }

    pub fn to_line(&self) -> String {
        format!("{:.3}\t{:.3}\t{}", self.pos, self.dur, self.path.to_string_lossy())
    }
}

pub fn history_file() -> PathBuf {
    app_data_dir().join("history.txt")
}

pub fn load_history() -> Vec<HistoryEntry> {
    let Ok(text) = std::fs::read_to_string(history_file()) else {
        return Vec::new();
    };
    text.lines().filter_map(HistoryEntry::from_line).collect()
}

pub fn save_history(history: &[HistoryEntry]) {
    let mut out = String::new();
    for entry in history {
        out.push_str(&entry.to_line());
        out.push('\n');
    }
    if let Err(e) = write_atomic(&history_file(), &out) {
        eprintln!("保存历史记录失败（{}）：{e}", history_file().display());
    }
}

/// 把当前正在播放的本地文件位置写入历史记录
pub fn record_current_history(st: &mut PlayerState) {
    if st.streaming || !st.has_video {
        return;
    }
    let (Some(cur), Some(loaded)) = (st.current, st.loaded) else { return };
    if cur != loaded {
        return;
    }
    let Some(path) = st.playlist.get(cur).cloned() else { return };
    if !path.is_file() {
        return;
    }
    let Some(mpv) = st.mpv.as_ref() else { return };
    let (Some(pos), dur) = (mpv.time_pos(), mpv.duration().unwrap_or(0.0)) else { return };
    if pos < 1.0 || dur <= 0.0 {
        return;
    }
    st.history.retain(|e| e.path != path);
    st.history.push(HistoryEntry { path, pos, dur });
    if st.history.len() > HISTORY_MAX {
        let extra = st.history.len() - HISTORY_MAX;
        st.history.drain(..extra);
    }
    save_history(&st.history);
    st.last_hist_save = Instant::now();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_line_roundtrip() {
        let e = HistoryEntry {
            path: PathBuf::from("视频/a b.mp4"),
            pos: 123.456,
            dur: 600.0,
        };
        let parsed = HistoryEntry::from_line(&e.to_line()).unwrap();
        assert_eq!(parsed.path, e.path);
        assert!((parsed.pos - e.pos).abs() < 0.001);
        assert!((parsed.dur - e.dur).abs() < 0.001);
    }

    #[test]
    fn history_bad_lines_rejected() {
        assert!(HistoryEntry::from_line("abc\t10\tx.mp4").is_none());
        assert!(HistoryEntry::from_line("NaN\t10\tx.mp4").is_none());
        assert!(HistoryEntry::from_line("5\t10\t").is_none());
        assert!(HistoryEntry::from_line("5\t10").is_none());
    }

    fn test_dir(tag: &str) -> PathBuf {
        // cargo test 的工作目录即包根目录，相对路径下所有临时文件仍在项目 target/ 内
        let base = PathBuf::from("target")
            .join("unit-test-tmp")
            .join(format!("{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn write_atomic_creates_parent_and_leaves_no_tmp() {
        let dir = test_dir("atomic");
        let f = dir.join("nested").join("settings.txt");
        write_atomic(&f, "loop=list\n").unwrap();
        write_atomic(&f, "loop=single\n").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "loop=single\n");
        let leftovers: Vec<_> = std::fs::read_dir(f.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "tmp files left: {leftovers:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migration_copies_only_missing_and_keeps_legacy() {
        let base = test_dir("migrate");
        let legacy = base.join("legacy");
        let data = base.join("data");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("settings.txt"), "loop=single\n").unwrap();
        std::fs::write(legacy.join("history.txt"), "1.000\t10.000\tx\n").unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("settings.txt"), "loop=list\n").unwrap();

        let n = migrate_config_files(&data, Some(&legacy));
        assert_eq!(n, 1, "only history.txt should be migrated");
        assert_eq!(std::fs::read_to_string(data.join("settings.txt")).unwrap(), "loop=list\n");
        assert!(data.join("history.txt").is_file());
        assert!(legacy.join("history.txt").is_file(), "legacy source must be kept");
        assert_eq!(migrate_config_files(&data, Some(&legacy)), 0, "second run is no-op");
        assert_eq!(migrate_config_files(&data, None), 0);
        let _ = std::fs::remove_dir_all(&base);
    }
}
