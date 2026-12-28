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

/// 磁力临时下载缓存目录：`<root>/cache`（只放未完成任务的临时数据，可随时清理）
pub fn cache_dir() -> PathBuf {
    app_root_dir().join("cache")
}

/// 已完成磁力视频的归档目录：`<root>/downloads`（普通本地视频，清缓存不会碰到）
pub fn downloads_dir() -> PathBuf {
    app_root_dir().join("downloads")
}

/// 磁力任务元数据文件：`<root>/data/magnets.txt`
pub fn magnets_file() -> PathBuf {
    app_data_dir().join("magnets.txt")
}

/// 一条持久化的磁力任务记录（tab 分隔，便于人工查看与编辑）
#[derive(Clone, Debug, PartialEq)]
pub struct MagnetRecord {
    pub hash: String,
    pub magnet: String,
    pub title: String,
    /// 归档后的本地视频路径；None 表示尚未下完
    pub archived: Option<PathBuf>,
    /// 临时下载子目录名（librqbit 用种子名而非 hash 命名，用于精确清理/删除）
    pub cache_dir: Option<String>,
    /// 是否明确完成过（仅凭此凭据或 .haiwan-done 标记才允许从 cache/ 自动归档）
    pub complete: bool,
}

impl MagnetRecord {
    pub fn from_line(line: &str) -> Option<Self> {
        let mut parts = line.splitn(6, '\t');
        let hash = parts.next()?.trim().to_string();
        let magnet = parts.next()?.trim().to_string();
        let title = parts.next()?.trim().to_string();
        let archived = parts
            .next()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let cache_dir = parts
            .next()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let complete = parts.next().map(|s| s.trim() == "1").unwrap_or(false);
        if hash.is_empty() && magnet.is_empty() && archived.is_none() {
            None
        } else {
            Some(Self { hash, magnet, title, archived, cache_dir, complete })
        }
    }

    pub fn to_line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            self.hash,
            self.magnet.replace(['\t', '\n', '\r'], " "),
            self.title.replace(['\t', '\n', '\r'], " "),
            self.archived
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            self.cache_dir
                .as_deref()
                .unwrap_or_default()
                .replace(['\t', '\n', '\r'], " "),
            if self.complete { "1" } else { "0" }
        )
    }
}

pub fn load_magnet_records() -> Vec<MagnetRecord> {
    let Ok(text) = std::fs::read_to_string(magnets_file()) else {
        return Vec::new();
    };
    text.lines().filter_map(MagnetRecord::from_line).collect()
}

pub fn save_magnet_records(list: &[MagnetRecord]) {
    let mut out = String::new();
    for r in list {
        out.push_str(&r.to_line());
        out.push('\n');
    }
    if let Err(e) = write_atomic(&magnets_file(), &out) {
        eprintln!("保存磁力任务记录失败（{}）：{e}", magnets_file().display());
    }
}

/// 把种子里的文件名转成 Windows 安全文件名（去掉非法字符并限长，保留扩展名）
pub fn safe_media_filename(title: &str, hash: &str) -> String {
    let trimmed = title.trim();
    let (stem, ext) = match trimmed.rsplit_once('.') {
        Some((s, e))
            if !s.is_empty()
                && !e.is_empty()
                && e.len() <= 8
                && e.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            (s, format!(".{e}"))
        }
        _ => (trimmed, ".mp4".to_string()),
    };
    let cleaned: String = stem
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.');
    let stem: String = cleaned.chars().take(80).collect();
    let stem = if stem.is_empty() {
        format!("magnet-{}", hash.chars().take(12).collect::<String>())
    } else {
        stem
    };
    format!("{stem}{ext}")
}

/// 计算目录总字节数（含子目录）
pub fn dir_size_of(p: &Path) -> u64 {
    if let Ok(md) = std::fs::metadata(p) {
        if md.is_file() {
            return md.len();
        }
        if md.is_dir() {
            return std::fs::read_dir(p)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| dir_size_of(&e.path()))
                .sum();
        }
    }
    0
}

/// 把已下完的视频从 cache/<hash>/ 归档到 downloads/，返回归档后的本地路径。
/// 同盘 rename 瞬时完成、不额外占空间；跨盘回退为复制+长度校验+删源。
pub fn archive_video(src: &Path, title: &str, hash: &str) -> io::Result<PathBuf> {
    archive_video_in(src, &downloads_dir(), title, hash)
}

pub fn archive_video_in(src: &Path, dir: &Path, title: &str, hash: &str) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let fname = safe_media_filename(title, hash);
    let stem = Path::new(&fname)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "video".into());
    let ext = Path::new(&fname)
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    let short: String = hash.chars().take(6).collect();
    // 无 hash 时用进程号+时间低 6 位生成稳定后缀，避免生成 "xxx [].mp4" 并撞名覆盖
    let fallback_tag = format!(
        "{:06x}",
        (std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0)
            ^ (std::process::id() as u64))
            & 0xfff_fff
    );
    let tag = if short.is_empty() { fallback_tag.as_str() } else { short.as_str() };

    // 严格寻找一个不存在的目标名：绝不覆盖已有归档文件
    let mut dst = dir.join(&fname);
    if dst.exists() {
        dst = dir.join(format!("{stem} [{tag}]{ext}"));
        let mut seq = 2u32;
        while dst.exists() {
            dst = dir.join(format!("{stem} [{tag}-{seq}]{ext}"));
            seq += 1;
            if seq > 1000 {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, "归档目录同名文件过多"));
            }
        }
    }
    if std::fs::rename(src, &dst).is_ok() {
        return Ok(dst);
    }
    // 跨盘或 rename 被拒：目标必须仍不存在，复制后做长度校验，失败即清理半成品
    if dst.exists() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "归档目标已存在"));
    }
    std::fs::copy(src, &dst)?;
    let src_len = std::fs::metadata(src)?.len();
    if std::fs::metadata(&dst)?.len() == src_len {
        let _ = std::fs::remove_file(src);
        Ok(dst)
    } else {
        let _ = std::fs::remove_file(&dst);
        Err(io::Error::new(io::ErrorKind::Other, "归档复制校验失败"))
    }
}

/// 删除单个磁力任务对应的归档文件与其临时下载子目录，返回释放字节数。
/// cache_dir 优先（librqbit 用种子名作目录名），否则退回 40 位 hex hash；均校验防止路径穿越。
pub fn remove_magnet_files(hash: &str, archived: Option<&Path>, cache_dir_name: Option<&str>) -> u64 {
    remove_magnet_files_in(hash, archived, cache_dir_name, &cache_dir())
}

fn is_safe_entry_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['\\', '/', ':'])
}

pub fn remove_magnet_files_in(
    hash: &str,
    archived: Option<&Path>,
    cache_dir_name: Option<&str>,
    cache: &Path,
) -> u64 {
    let mut freed = 0;
    if let Some(p) = archived {
        if p.is_file() {
            freed += dir_size_of(p);
            let _ = std::fs::remove_file(p);
        }
    }
    let name = cache_dir_name
        .filter(|n| is_safe_entry_name(n))
        .map(|s| s.to_string())
        .or_else(|| {
            if !hash.is_empty() && hash.chars().all(|c| c.is_ascii_hexdigit()) {
                Some(hash.to_string())
            } else {
                None
            }
        });
    if let Some(name) = name {
        let d = cache.join(name);
        if d.is_dir() {
            freed += dir_size_of(&d);
            let _ = std::fs::remove_dir_all(&d);
        }
    }
    freed
}

/// 删除 cache/ 下指定的单个临时子目录（归档完成后清理字幕/海报等残留），返回释放字节数
pub fn clean_cache_subdir(name: &str) -> u64 {
    if !is_safe_entry_name(name) {
        return 0;
    }
    let d = cache_dir().join(name);
    if !d.is_dir() {
        return 0;
    }
    let sz = dir_size_of(&d);
    let _ = std::fs::remove_dir_all(&d);
    sz
}

/// 完成标记文件名：手工确认旧缓存已下完后可放入该目录，启动才会归档。
pub const DONE_MARKER: &str = ".haiwan-done";

/// 启动时把「有明确完成凭据」的旧缓存视频归档到 downloads/。
/// librqbit 会把未完成文件预置成完整大小，磁盘文件大小不能代表下载完成，因此
/// 绝不靠猜大小归档；仅当目录内有 `.haiwan-done`，或 magnets.txt 中有
/// `complete=1` 且未归档的记录匹配该目录名/hash 时才处理。无凭据目录一律保留原样。
pub fn archive_legacy_cache(records: &[MagnetRecord]) -> Vec<MagnetRecord> {
    let Ok(entries) = std::fs::read_dir(cache_dir()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_safe_entry_name(&name) {
            continue;
        }
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let confirmed = dir.join(DONE_MARKER).is_file()
            || records.iter().any(|r| {
                r.complete
                    && r.archived.is_none()
                    && (r.cache_dir.as_deref() == Some(name.as_str())
                        || (r.hash.len() == 40 && r.hash == name))
            });
        if !confirmed {
            continue;
        }
        let Ok(files) = std::fs::read_dir(&dir) else { continue };
        let mut best: Option<(u64, PathBuf)> = None;
        for f in files.flatten() {
            let p = f.path();
            if !p.is_file() || p.file_name().map(|n| n == DONE_MARKER).unwrap_or(false) {
                continue;
            }
            if !crate::torrent::is_video_name(&p.to_string_lossy()) {
                continue;
            }
            if let Ok(md) = std::fs::metadata(&p) {
                if md.len() > 0 && best.as_ref().map(|b| md.len() > b.0).unwrap_or(true) {
                    best = Some((md.len(), p));
                }
            }
        }
        let Some((_sz, src)) = best else { continue };
        let title = src
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.clone());
        let hash = if name.len() == 40 && name.chars().all(|c| c.is_ascii_hexdigit()) {
            name.clone()
        } else {
            String::new()
        };
        let key = if hash.is_empty() { &name } else { &hash };
        match archive_video(&src, &title, key) {
            Ok(dst) => {
                let _ = std::fs::remove_dir_all(&dir);
                let rec = records.iter().find(|r| {
                    r.complete
                        && r.archived.is_none()
                        && (r.cache_dir.as_deref() == Some(name.as_str())
                            || (r.hash.len() == 40 && r.hash == name))
                });
                out.push(MagnetRecord {
                    hash: rec.map(|r| r.hash.clone()).unwrap_or(hash),
                    magnet: rec.map(|r| r.magnet.clone()).unwrap_or_default(),
                    title,
                    archived: Some(dst),
                    cache_dir: Some(name),
                    complete: true,
                });
            }
            Err(e) => eprintln!("归档旧缓存 {} 失败：{e}", dir.display()),
        }
    }
    out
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

/// 清理临时下载缓存目录内的内容（保留 cache 根目录本身），返回 (删除的项目数, 释放的字节数)。
/// `skip_hashes` 中的 hash 目录（当前正在下载/暂停续传的任务）会被保留；
/// 已下完的视频都在 downloads/，本函数绝不触碰。被占用的文件删除失败自动跳过。
pub fn clean_temp_cache(dir: &Path, skip_hashes: &[String]) -> (usize, u64) {
    let mut count = 0usize;
    let mut freed = 0u64;
    let Ok(entries) = std::fs::read_dir(dir) else { return (0, 0) };
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.is_empty() && skip_hashes.iter().any(|h| h == &name) {
            continue;
        }
        let sz = dir_size_of(&p);
        let ok = if p.is_dir() {
            std::fs::remove_dir_all(&p).is_ok()
        } else {
            std::fs::remove_file(&p).is_ok()
        };
        if ok {
            count += 1;
            freed += sz;
        }
    }
    (count, freed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// HAIWAN_HOME 是进程级环境变量，隔离目录的相关测试必须串行执行
    static HOME_LOCK: Mutex<()> = Mutex::new(());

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

    #[test]
    fn clean_cache_removes_entries_keeps_root() {
        let root = test_dir("clean-cache").join("cache");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("a.mp4"), vec![1u8; 1000]).unwrap();
        std::fs::write(root.join("sub").join("b.mp4"), vec![2u8; 2000]).unwrap();
        let (count, freed) = clean_temp_cache(&root, &[]);
        assert_eq!(count, 2);
        assert_eq!(freed, 3000);
        assert!(root.is_dir(), "cache root dir must remain");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        assert_eq!(clean_temp_cache(&root, &[]), (0, 0));
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn magnet_record_roundtrip() {
        let r = MagnetRecord {
            hash: "0123456789abcdef0123456789abcdef01234567".into(),
            magnet: "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".into(),
            title: "Tears of Steel.webm".into(),
            archived: Some(PathBuf::from("D:\\haiwan-player\\dist\\downloads\\Tears of Steel.webm")),
            cache_dir: Some("Tears of Steel".into()),
            complete: true,
        };
        assert_eq!(MagnetRecord::from_line(&r.to_line()), Some(r));
        assert!(MagnetRecord::from_line("h\tm\tt\t\t\t1").unwrap().complete);
        assert!(!MagnetRecord::from_line("h\tm\tt\t\t\t0").unwrap().complete);
        assert!(!MagnetRecord::from_line("h\tm\tt\t\t").unwrap().complete);
        assert!(MagnetRecord::from_line("").is_none());
    }

    #[test]
    fn safe_filename_strips_illegal_chars_and_keeps_ext() {
        let s = safe_media_filename("A/B:C*? \"<D>|Movie.MKV", "abcdef123456");
        assert!(!s.contains('/') && !s.contains(':') && !s.contains('*'));
        assert!(s.ends_with(".MKV"));
        assert_eq!(safe_media_filename("   ", "abcdef123456"), "magnet-abcdef123456.mp4");
    }

    #[test]
    fn clean_temp_cache_skips_active_hash_and_keeps_downloads() {
        let base = test_dir("clean-temp");
        let cache = base.join("cache");
        let downloads = base.join("downloads");
        let active = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        std::fs::create_dir_all(cache.join(active)).unwrap();
        std::fs::write(cache.join(active).join("part.mp4"), vec![1u8; 500]).unwrap();
        std::fs::create_dir_all(cache.join("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")).unwrap();
        std::fs::write(cache.join("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").join("old.mp4"), vec![2u8; 300]).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::write(downloads.join("done.mp4"), vec![3u8; 700]).unwrap();

        let (n, freed) = clean_temp_cache(&cache, &[active.to_string()]);
        assert_eq!(n, 1);
        assert_eq!(freed, 300);
        assert!(cache.join(active).join("part.mp4").is_file(), "active cache must survive");
        assert!(downloads.join("done.mp4").is_file(), "downloads must not be touched");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn remove_single_by_seed_name_cache_dir() {
        let base = test_dir("remove-seed-name");
        let cache = base.join("cache");
        let seed_dir = cache.join("Tears of Steel");
        std::fs::create_dir_all(&seed_dir).unwrap();
        std::fs::write(seed_dir.join("part.webm"), vec![5u8; 800]).unwrap();
        let dl = base.join("downloads").join("Tears of Steel.webm");
        std::fs::create_dir_all(dl.parent().unwrap()).unwrap();
        std::fs::write(&dl, vec![6u8; 400]).unwrap();

        let (n, freed) = clean_temp_cache(&cache, &["Tears of Steel".to_string()]);
        assert_eq!((n, freed), (0, 0), "active seed-name cache dir must be skipped");
        let freed = remove_magnet_files_in("", Some(&dl), Some("Tears of Steel"), &cache);
        assert_eq!(freed, 1200);
        assert!(!seed_dir.exists() && !dl.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn archive_video_and_remove_single() {
        let _guard = HOME_LOCK.lock().unwrap();
        let base = test_dir("archive");
        let cache = base.join("cache");
        let cache_entry = cache.join("abcdef0123456789abcdef0123456789abcdef01");
        std::fs::create_dir_all(&cache_entry).unwrap();
        std::fs::write(cache_entry.join("video.mp4"), vec![7u8; 4096]).unwrap();
        let hash = "abcdef0123456789abcdef0123456789abcdef01";

        let prev = std::env::var_os(HOME_ENV);
        std::env::set_var(HOME_ENV, &base);
        let dst = archive_video(&cache_entry.join("video.mp4"), "My Movie.mp4", hash).unwrap();
        assert_eq!(dst, downloads_dir().join("My Movie.mp4"));
        assert!(dst.is_file());
        assert!(!cache_entry.join("video.mp4").exists());
        std::fs::write(cache_entry.join("left.mp4"), vec![8u8; 100]).unwrap();
        let freed = remove_magnet_files_in(hash, Some(&dst), None, &cache);
        assert_eq!(freed, 4196);
        assert!(!dst.exists());
        assert!(!cache_entry.exists());
        if let Some(v) = prev { std::env::set_var(HOME_ENV, v); } else { std::env::remove_var(HOME_ENV); }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn archive_video_in_never_overwrites_existing() {
        let base = test_dir("archive-nonoverwrite");
        let dl = base.join("downloads");
        let src1 = base.join("src1.mp4");
        let src2 = base.join("src2.mp4");
        std::fs::write(&src1, vec![1u8; 100]).unwrap();
        std::fs::write(&src2, vec![2u8; 200]).unwrap();

        // 空 hash + 同名视频：两次归档必须得到两个不同文件，且内容互不覆盖
        let d1 = archive_video_in(&src1, &dl, "Same Movie.mp4", "").unwrap();
        let d2 = archive_video_in(&src2, &dl, "Same Movie.mp4", "").unwrap();
        assert_ne!(d1, d2);
        assert_eq!(std::fs::read(&d1).unwrap(), vec![1u8; 100]);
        assert_eq!(std::fs::read(&d2).unwrap(), vec![2u8; 200]);

        std::fs::write(&src1, vec![5u8; 300]).unwrap();
        let d3 = archive_video_in(&src1, &dl, "Same Movie.mp4", "abcdef123456").unwrap();
        assert_ne!(d3, d1);
        assert_ne!(d3, d2);
        assert_eq!(std::fs::read(&d1).unwrap(), vec![1u8; 100]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn archive_legacy_cache_requires_completion_credential() {
        let _guard = HOME_LOCK.lock().unwrap();
        let base = test_dir("legacy-archive");
        let cache = base.join("cache");
        // 未完成缓存：磁盘上有完整大小的文件但没有完成凭据
        let partial = cache.join("Partial Movie");
        std::fs::create_dir_all(&partial).unwrap();
        std::fs::write(partial.join("partial.mp4"), vec![9u8; 4096]).unwrap();
        // 带完成标记的旧缓存
        let done = cache.join("Old Movie");
        std::fs::create_dir_all(&done).unwrap();
        std::fs::write(done.join("old.mp4"), vec![3u8; 2048]).unwrap();
        std::fs::write(done.join(DONE_MARKER), b"").unwrap();
        // magnets.txt 明确标为完成但未归档的缓存
        let hash = "0123456789abcdef0123456789abcdef01234567";
        let recorded = cache.join(hash);
        std::fs::create_dir_all(&recorded).unwrap();
        std::fs::write(recorded.join("rec.webm"), vec![4u8; 1024]).unwrap();
        let rec = MagnetRecord {
            hash: hash.into(),
            magnet: format!("magnet:?xt=urn:btih:{hash}"),
            title: "rec.webm".into(),
            archived: None,
            cache_dir: Some(hash.into()),
            complete: true,
        };

        let prev = std::env::var_os(HOME_ENV);
        std::env::set_var(HOME_ENV, &base);
        let out = archive_legacy_cache(&[rec]);
        assert_eq!(out.len(), 2, "only credentialed caches should be archived");
        assert!(partial.join("partial.mp4").is_file(), "unconfirmed cache must be left untouched");
        assert!(!done.exists() && !recorded.exists());
        assert_eq!(std::fs::metadata(base.join("downloads").join("old.mp4")).unwrap().len(), 2048);
        assert_eq!(std::fs::metadata(base.join("downloads").join("rec.webm")).unwrap().len(), 1024);
        if let Some(v) = prev { std::env::set_var(HOME_ENV, v); } else { std::env::remove_var(HOME_ENV); }
        let _ = std::fs::remove_dir_all(&base);
    }
}
