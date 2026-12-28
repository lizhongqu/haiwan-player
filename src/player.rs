//! 播放会话操作：加载/停止/切歌、磁力流接入、播放列表同步、截图、提示与菜单关闭状态。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::window::Fullscreen;
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, ModelRc, SharedString};

use crate::state::{set_cursor_visible, MagnetStatus, MagnetTask, PlayerState};
use crate::store::{
    archive_legacy_cache, file_name_of, load_magnet_records, record_current_history,
    remove_magnet_files, save_magnet_records, save_playlist, MagnetRecord,
};
use crate::torrent::{extract_info_hash, TorrentEngine};
use crate::util::{fmt_size, to_abs};
use crate::{win32, AppWindow, MagnetTaskItem, PlaylistItem};

pub fn show_notice(app: &AppWindow, st: &mut PlayerState, text: &str) {
    app.set_notice(text.into());
    st.notice_until = Some(Instant::now() + Duration::from_secs(4));
}

pub fn close_popup(app: &AppWindow, st: &mut PlayerState) {
    if app.get_popup_open() {
        st.last_popup_closed = Some(Instant::now());
    }
    app.set_popup_open(false);
    st.popup_actions.clear();
    st.popup_nav.clear();
}

pub fn toggle_play(app: &AppWindow, st: &mut PlayerState) {
    let Some(mpv) = st.mpv.as_ref() else { return };
    if !st.has_video {
        return;
    }
    if mpv.eof_reached() {
        let _ = mpv.seek_absolute(0.0);
        let _ = mpv.set_pause(false);
        st.last_eof = false;
        app.set_is_playing(true);
    } else {
        let paused = mpv.pause().unwrap_or(true);
        let _ = mpv.set_pause(!paused);
        app.set_is_playing(paused);
    }
}

/// 构造归属主窗口的文件对话框（有 owner 后系统保证模态与居中，不会点到后面的播放器）
pub fn parented_file_dialog(app: &AppWindow) -> rfd::FileDialog {
    let mut out = rfd::FileDialog::new();
    let _ = app.window().with_winit_window(|w| {
        out = rfd::FileDialog::new().set_parent(w);
    });
    out
}

pub fn add_external_subtitle(app: &AppWindow, st: &mut PlayerState) {
    if st.mpv.is_none() || !st.has_video {
        show_notice(app, st, "请先播放视频再加载字幕");
        return;
    }
    if let Some(path) = parented_file_dialog(app)
        .add_filter("字幕文件", &["srt", "ass", "ssa", "sub", "vtt", "idx"])
        .add_filter("所有文件", &["*"])
        .pick_file()
    {
        let pstr = path.to_string_lossy().to_string();
        let ok = st.mpv.as_ref().map(|m| m.cmd(&["sub-add", &pstr, "select"]).is_ok()).unwrap_or(false);
        if ok {
            show_notice(app, st, &format!("已加载字幕：{}", file_name_of(&path)));
        } else {
            show_notice(app, st, "字幕加载失败（格式不支持）");
        }
    }
}

pub fn take_screenshot(app: &AppWindow, st: &mut PlayerState) {
    if st.mpv.is_none() || !st.has_video {
        show_notice(app, st, "请先播放视频再截图");
        return;
    }
    let dir = crate::store::screenshots_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        show_notice(app, st, &format!("无法创建截图目录：{e}"));
        return;
    }
    let stamp = win32::local_stamp();
    let mut file = dir.join(format!("shot-{stamp}.png"));
    let mut seq = 1;
    while file.exists() {
        file = dir.join(format!("shot-{stamp}-{seq}.png"));
        seq += 1;
    }
    let pstr = file.to_string_lossy().to_string();
    let res = st.mpv.as_ref().map(|m| m.screenshot_to_file(&pstr)).unwrap_or(Err("mpv 未就绪".into()));
    match res {
        Ok(()) => show_notice(app, st, &format!("截图已保存：screenshots/{}", file_name_of(&file))),
        Err(e) => show_notice(app, st, &format!("截图失败：{e}")),
    }
}

pub fn open_files_dialog(app: &AppWindow, st: &mut PlayerState) {
    if let Some(paths) = parented_file_dialog(app)
        .add_filter(
            "视频文件",
            &[
                "mp4", "mkv", "avi", "mov", "flv", "wmv", "webm", "ts", "m4v", "mpg",
                "mpeg", "rmvb", "3gp", "m3u8",
            ],
        )
        .add_filter("所有文件", &["*"])
        .pick_files()
    {
        add_files(app, st, paths, true);
    }
}

/// 把播放列表同步到界面模型，并写入磁盘（播放列表持久化）
pub fn refresh_playlist(st: &PlayerState) {
    let items: Vec<PlaylistItem> = st
        .playlist
        .iter()
        .map(|p| PlaylistItem {
            name: SharedString::from(file_name_of(p)),
        })
        .collect();
    st.model.set_vec(items);
    save_playlist(&st.playlist);
}

/// 只把当前播放从磁力流切走（切去播本地文件/停止画面时调用），不停止后台磁力下载任务：
/// 递增请求号仅用于取消“尚未 Ready 的自动起播”，下载任务本身继续留在后台跑。
pub fn detach_magnet_stream(app: &AppWindow, st: &mut PlayerState) {
    st.magnet_autoplay = false;
    st.streaming = false;
    if !app.get_stream_status().is_empty() {
        app.set_stream_status("".into());
    }
}

/// 手动彻底停止磁力下载任务（保留磁盘上已下载的缓存文件），并撤掉托盘驻留
pub fn stop_magnet_task(app: &AppWindow, st: &mut PlayerState) {
    st.magnet_autoplay = false;
    st.magnet_stream_url = None;
    st.torrent_req = st.torrent_req.wrapping_add(1);
    if let Some(t) = st.torrent.as_ref() {
        t.stop();
    }
    st.magnet_downloading = false;
    st.magnet_dl_paused = false;
    st.streaming = false;
    st.bg_resident = false;
    app.set_stream_status("".into());
    app.set_magnet_status("".into());
    crate::tray::hide_tray(st);
    for t in &mut st.magnet_tasks {
        if t.active {
            t.active = false;
            if t.status != MagnetStatus::Finished && t.status != MagnetStatus::Failed {
                t.status = MagnetStatus::Paused;
            }
        }
    }
    refresh_magnet_tasks(app, st);
}

/// 把当前任务列表持久化到 data/magnets.txt
pub fn save_magnet_records_from_state(st: &PlayerState) {
    let records: Vec<MagnetRecord> = st
        .magnet_tasks
        .iter()
        .map(|t| MagnetRecord {
            hash: t.hash.clone(),
            magnet: t.magnet.clone(),
            title: t.title.clone(),
            archived: t.local_path.clone(),
            cache_dir: t.cache_dir.clone(),
            complete: t.status == MagnetStatus::Finished && t.local_path.is_some(),
        })
        .collect();
    save_magnet_records(&records);
}

/// 刷新侧栏磁力任务模型、底栏常驻状态与托盘进度文本（与 streaming / magnet-open 完全解耦）
pub fn refresh_magnet_tasks(app: &AppWindow, st: &mut PlayerState) {
    let items: Vec<MagnetTaskItem> = st
        .magnet_tasks
        .iter()
        .map(|t| {
            let active_stream = st.streaming && t.req != 0 && t.req == st.torrent_req;
            t.to_ui(active_stream)
        })
        .collect();
    st.magnet_model.set_vec(items);
    // 仅「正在实际下载」才触发关窗驻留与托盘；手动暂停的任务保留在侧栏和缓存里，关窗直接退出
    st.magnet_downloading = st
        .magnet_tasks
        .iter()
        .any(|t| t.active && !matches!(t.status, MagnetStatus::Paused | MagnetStatus::Failed))
        || st.pending_archive.is_some();
    let status = st
        .magnet_tasks
        .iter()
        .rev()
        .find(|t| t.active)
        .map(|t| t.progress_text())
        .unwrap_or_default();
    st.magnet_progress_text = status.clone();
    if app.get_stream_status().as_str() != status {
        app.set_stream_status(status.into());
    }
}

/// 启动时恢复磁力任务列表；旧版留在 cache/ 里已下完的视频自动归档到 downloads/
fn same_magnet_task(a: &MagnetTask, b: &MagnetRecord) -> bool {
    (!a.hash.is_empty() && a.hash == b.hash)
        || (a.cache_dir.is_some() && a.cache_dir == b.cache_dir)
        || (!a.magnet.is_empty() && a.magnet == b.magnet)
        || (!a.title.is_empty() && a.title == b.title && !b.title.is_empty())
}

pub fn init_magnet_tasks(app: &AppWindow, st: &mut PlayerState) {
    let records = load_magnet_records();
    let mut tasks: Vec<MagnetTask> = Vec::new();
    for rec in records.iter().cloned() {
        let local_path = rec.archived.filter(|p| p.is_file());
        tasks.push(MagnetTask {
            req: 0,
            hash: rec.hash,
            magnet: rec.magnet,
            title: rec.title,
            status: if local_path.is_some() { MagnetStatus::Finished } else { MagnetStatus::Paused },
            loaded: 0,
            total: 0,
            speed_bps: 0,
            error: String::new(),
            local_path,
            cache_dir: rec.cache_dir,
            stream_url: None,
            active: false,
        });
    }
    for rec in archive_legacy_cache(&records) {
        let archived = rec.archived.clone().filter(|p| p.is_file());
        if let Some(existing) = tasks.iter_mut().find(|t| same_magnet_task(t, &rec)) {
            if archived.is_some() {
                existing.local_path = archived;
                existing.status = MagnetStatus::Finished;
            }
            if existing.hash.is_empty() {
                existing.hash = rec.hash;
            }
            if existing.magnet.is_empty() {
                existing.magnet = rec.magnet;
            }
            if existing.title.is_empty() {
                existing.title = rec.title;
            }
            if existing.cache_dir.is_none() {
                existing.cache_dir = rec.cache_dir;
            }
        } else {
            tasks.push(MagnetTask {
                req: 0,
                hash: rec.hash,
                magnet: rec.magnet,
                title: rec.title,
                status: if archived.is_some() { MagnetStatus::Finished } else { MagnetStatus::Paused },
                loaded: 0,
                total: 0,
                speed_bps: 0,
                error: String::new(),
                local_path: archived,
                cache_dir: rec.cache_dir,
                stream_url: None,
                active: false,
            });
        }
    }
    st.magnet_tasks = tasks;
    save_magnet_records_from_state(st);
    app.set_magnet_items(ModelRc::from(st.magnet_model.clone()));
    refresh_magnet_tasks(app, st);
}

/// 从磁力链接的 dn= 参数提取可读标题（简单 percent-decode）
fn extract_display_name(magnet: &str) -> String {
    let lower = magnet.to_ascii_lowercase();
    let Some(pos) = lower.find("&dn=") else { return String::new() };
    let rest = &magnet[pos + 4..];
    let raw = rest.split('&').next().unwrap_or("");
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&raw[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 提交磁力链接：按 info hash 去重入列并启动后台解析/续下
pub fn submit_magnet_link(app: &AppWindow, st: &mut PlayerState, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        app.set_magnet_status("请先粘贴磁力链接（magnet:?xt=urn:btih:...）".into());
        return;
    }
    let hash = extract_info_hash(text);
    let dn = extract_display_name(text);
    let idx = st.magnet_tasks.iter().position(|t| !hash.is_empty() && t.hash == hash)
        .or_else(|| st.magnet_tasks.iter().position(|t| t.magnet == text))
        .or_else(|| {
            st.magnet_tasks
                .iter()
                .position(|t| !dn.is_empty() && !t.title.is_empty() && t.title == dn)
        });
    let idx = match idx {
        Some(i) => i,
        None => {
            st.magnet_tasks.push(MagnetTask {
                req: 0,
                hash: hash.clone(),
                magnet: text.to_string(),
                title: dn.clone(),
                status: MagnetStatus::Parsing,
                loaded: 0,
                total: 0,
                speed_bps: 0,
                error: String::new(),
                local_path: None,
                cache_dir: None,
                stream_url: None,
                active: false,
            });
            st.magnet_tasks.len() - 1
        }
    };
    // 若该项已归档完成，按磁力重新提交时直接切回放，不重复下载
    if let Some(p) = st.magnet_tasks[idx].local_path.clone().filter(|p| p.is_file()) {
        show_notice(app, st, "该磁力视频已缓存，直接打开本地文件播放");
        play_archived_path(app, st, p);
        return;
    }
    start_magnet_task(app, st, idx, text);
}

/// 启动/重启任务列表中第 idx 项对应的后台下载
fn start_magnet_task(app: &AppWindow, st: &mut PlayerState, idx: usize, magnet: &str) {
    if st.torrent.is_none() {
        st.torrent = Some(TorrentEngine::new());
    }
    if let Some(t) = st.torrent.as_ref() {
        t.stop();
    }
    for task in &mut st.magnet_tasks {
        if task.active {
            task.active = false;
            if task.status != MagnetStatus::Finished && task.status != MagnetStatus::Failed {
                task.status = MagnetStatus::Paused;
            }
        }
    }
    st.streaming = false;
    st.magnet_stream_url = None;
    st.magnet_autoplay = true;
    st.magnet_dl_paused = false;
    st.torrent_req = st.torrent_req.wrapping_add(1);
    let req = st.torrent_req;
    if let Some(task) = st.magnet_tasks.get_mut(idx) {
        task.req = req;
        task.active = true;
        task.status = MagnetStatus::Parsing;
        task.error.clear();
        task.speed_bps = 0;
    }
    app.set_stream_status("".into());
    app.set_magnet_status("解析种子中…（最多等待 60 秒）".into());
    if let Some(t) = st.torrent.as_ref() {
        t.play(req, magnet);
    }
    refresh_magnet_tasks(app, st);
}

/// 点击侧栏磁力任务项：已缓存直接播本地文件，未完成则启动/唤醒它的下载与自动起播
pub fn activate_magnet_task(app: &AppWindow, st: &mut PlayerState, idx: usize) {
    let Some(task) = st.magnet_tasks.get(idx).cloned() else { return };
    if let Some(p) = task.local_path.filter(|p| p.is_file()) {
        show_notice(app, st, "打开已缓存的本地视频");
        play_archived_path(app, st, p);
        return;
    }
    if task.magnet.trim().is_empty() {
        show_notice(app, st, "该旧缓存缺少磁力链接，无法续下；可重新粘贴磁力链接播放");
        return;
    }
    start_magnet_task(app, st, idx, &task.magnet);
}

/// 在播放列表中定位或追加归档视频并播放
pub fn play_archived_path(app: &AppWindow, st: &mut PlayerState, path: PathBuf) {
    let idx = match st.playlist.iter().position(|p| p == &path) {
        Some(i) => i,
        None => {
            st.playlist.push(path);
            let i = st.playlist.len() - 1;
            refresh_playlist(st);
            i
        }
    };
    load_index(app, st, idx);
}

/// 单条删除磁力任务：只删这一个归档文件与它自己的 cache/<hash>，其它视频完全不受影响
pub fn remove_magnet_task_item(app: &AppWindow, st: &mut PlayerState, idx: usize) {
    if idx >= st.magnet_tasks.len() {
        return;
    }
    let task = st.magnet_tasks[idx].clone();
    let was_streaming = st.streaming && task.req != 0 && task.req == st.torrent_req;
    if was_streaming {
        stop_playback(app, st);
    } else if let Some(p) = &task.local_path {
        if st.current.and_then(|c| st.playlist.get(c)) == Some(p) {
            stop_playback(app, st);
        }
    }
    if task.active {
        if let Some(t) = st.torrent.as_ref() {
            t.stop();
        }
    }
    if let Some(p) = &task.local_path {
        if let Some(pos) = st.playlist.iter().position(|x| x == p) {
            st.playlist.remove(pos);
            if let Some(cur) = st.current {
                if pos < cur {
                    st.current = Some(cur - 1);
                } else if pos == cur {
                    st.current = None;
                }
            }
            if let Some(loaded) = st.loaded {
                if pos < loaded {
                    st.loaded = Some(loaded - 1);
                } else if pos == loaded {
                    st.loaded = None;
                }
            }
        }
    }
    let freed = remove_magnet_files(
        &task.hash,
        task.local_path.as_deref(),
        task.cache_dir.as_deref(),
    );
    st.magnet_tasks.remove(idx);
    if st.pending_archive.as_ref().map(|p| p.hash.as_str()) == Some(task.hash.as_str()) {
        st.pending_archive = None;
    }
    refresh_playlist(st);
    save_magnet_records_from_state(st);
    refresh_magnet_tasks(app, st);
    show_notice(
        app,
        st,
        &format!("已移除「{}」，释放 {}", if task.title.is_empty() { "磁力任务" } else { &task.title }, fmt_size(freed)),
    );
}

/// 有磁力任务时关窗进入后台：暂停播放，只用 Win32 SW_HIDE 隐藏原生窗口（保留 Slint 窗口的逻辑可见与 KeepAlive，
/// 避免 app.hide() 释放窗口 KeepAlive 导致计数归零、Slint 立即向事件循环发送 quit_event_loop 退出后台），
/// 原生 HWND / mpv 子窗口 / BT 会话全部保留。
pub fn enter_background(app: &AppWindow, st: &mut PlayerState) {
    record_current_history(st);
    close_popup(app, st);
    if let Some(mpv) = st.mpv.as_ref() {
        let _ = mpv.set_pause(true);
    }
    st.bg_paused_playback = st.has_video;
    app.set_is_playing(false);
    set_cursor_visible(true, st);
    st.bg_resident = true;
    // 先立即显示托盘（多一层 KeepAlive 保护，也让图标立刻可见），再用原生方式隐藏窗口
    crate::tick::sync_tray(st);
    if st.window_hwnd == 0 {
        st.window_hwnd = get_hwnd(app).unwrap_or(0);
    }
    if st.window_hwnd != 0 {
        unsafe { win32::ShowWindow(st.window_hwnd, win32::SW_HIDE) };
    }
}

/// 从后台驻留唤醒：重新显示原窗口与 mpv 画面、恢复播放，并按需续播已就绪但还没起播的磁力流
pub fn wake_from_background(app: &AppWindow, st: &mut PlayerState) {
    wake_from_background_quiet(app, st);
    bring_to_front(app, st);
}

/// 唤醒但不抢占前台（供单元验证在屏幕外静默执行，避免干扰用户当前操作）
pub fn wake_from_background_quiet(app: &AppWindow, st: &mut PlayerState) {
    if !st.bg_resident && app.window().is_visible() && st.window_hwnd != 0 {
        if unsafe { win32::IsWindowVisible(st.window_hwnd) } != 0 {
            return;
        }
    }
    st.bg_resident = false;
    crate::tray::hide_tray(st);
    if st.fullscreen {
        let _ = app.window().with_winit_window(|w| {
            w.set_fullscreen(Some(Fullscreen::Borderless(None)));
        });
    }
    // Slint 逻辑上窗口一直保持可见（未调用过 app.hide()）；恢复原生窗口显示与重绘
    let _ = app.show();
    st.bar_visible = true;
    app.set_bar_visible(true);
    st.last_activity = Instant::now();
    set_cursor_visible(true, st);
    if st.window_hwnd != 0 {
        unsafe {
            win32::ShowWindow(st.window_hwnd, 9); // SW_RESTORE
            win32::RedrawWindow(st.window_hwnd, std::ptr::null(), 0, win32::RDW_INVALIDATE | win32::RDW_ERASE | win32::RDW_ALLCHILDREN);
        }
    }
    app.window().request_redraw();

    if st.bg_paused_playback {
        if let Some(mpv) = st.mpv.as_ref() {
            let _ = mpv.set_pause(false);
        }
        st.bg_paused_playback = false;
    } else if st.magnet_autoplay && !st.streaming {
        if let Some((url, title)) = st.magnet_stream_url.clone() {
            st.magnet_autoplay = false;
            play_stream(app, st, &url, &title);
        }
    }
}

/// 开始播放磁力流：不进播放列表（避免重启后失效），清空当前选中项直接播本地流地址
pub fn play_stream(app: &AppWindow, st: &mut PlayerState, url: &str, title: &str) {
    close_popup(app, st);
    let Some(mpv) = st.mpv.as_ref() else { return };
    st.current = None;
    st.loaded = None;
    st.streaming = true;
    st.magnet_autoplay = false;
    st.last_eof = false;
    st.seek_guard = None;
    st.resume = None;
    app.set_current_index(-1);
    match mpv.load_url(url) {
        Ok(()) => {
            let _ = mpv.set_pause(false);
            // loadfile 后重发声道滤镜与字幕位置，避免新流重建滤镜链/重置 sub-pos
            let cm = st.settings.channel_mode.clone();
            crate::adjust::apply_channel_mode(st, &cm);
            crate::adjust::apply_sub_pos(st);
            st.has_video = true;
            app.set_has_video(true);
            app.set_progress(0.0);
            app.set_time_text("00:00 / 00:00".into());
            app.set_window_title(format!("海湾播放器 - {title}").into());
            if let Some(h) = st.mpv_hwnd {
                unsafe { win32::ShowWindow(h, win32::SW_SHOW) };
                st.shown = true;
            }
        }
        Err(e) => {
            st.streaming = false;
            app.set_magnet_status(format!("播放失败：{e}").into());
            app.set_status_text(format!("磁力播放失败：{e}").into());
        }
    }
}

/// 通过 Slint 的 winit 后端拿到窗口句柄（HWND）
pub fn get_hwnd(app: &AppWindow) -> Option<isize> {
    app.window()
        .with_winit_window(|w| {
            match w.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(h)) => Some(h.hwnd.get()),
                _ => None,
            }
        })
        .flatten()
}

/// 播放播放列表中的第 idx 项（mpv 尚未就绪时只记录下标，等 tick 里再加载）
pub fn load_index(app: &AppWindow, st: &mut PlayerState, idx: usize) {
    let Some(path) = st.playlist.get(idx).cloned() else {
        return;
    };
    record_current_history(st);
    close_popup(app, st);
    st.resume = None;
    // 切到本地文件播放：脱离磁力流画面，但后台磁力下载任务继续下载缓存
    detach_magnet_stream(app, st);
    let Some(mpv) = st.mpv.as_ref() else {
        st.current = Some(idx);
        return;
    };
    st.current = Some(idx);
    st.loaded = Some(idx);
    app.set_current_index(idx as i32);
    match mpv.load_file(&path) {
        Ok(()) => {
            // 上一个视频播完后 mpv 会保持 pause 状态，切新文件时要取消暂停
            let _ = mpv.set_pause(false);
            // loadfile 是命令队列串行执行的，这里紧跟着重发声道滤镜与字幕位置不会被重置
            let cm = st.settings.channel_mode.clone();
            crate::adjust::apply_channel_mode(st, &cm);
            crate::adjust::apply_sub_pos(st);
            st.has_video = true;
            st.last_eof = false;
            st.eof_cooldown = None;
            st.seek_guard = None;
            app.set_has_video(true);
            app.set_progress(0.0);
            app.set_time_text("00:00 / 00:00".into());
            app.set_window_title(format!("海湾播放器 - {}", file_name_of(&path)).into());
            // 查断点续播记录（超过 5 秒才续播；真正 seek 等 duration 就绪后在 tick 里做）
            let saved = st
                .history
                .iter()
                .rev()
                .find(|e| e.path == path)
                .map(|e| e.pos)
                .unwrap_or(0.0);
            if saved > 5.0 {
                st.resume = Some((idx, saved, Instant::now()));
            }
            if let Some(h) = st.mpv_hwnd {
                unsafe { win32::ShowWindow(h, win32::SW_SHOW) };
                st.shown = true;
            }
        }
        Err(e) => {
            app.set_status_text(format!("打开失败：{e}").into());
        }
    }
}

/// 停止播放并回到“没有视频”的状态
pub fn stop_playback(app: &AppWindow, st: &mut PlayerState) {
    record_current_history(st);
    close_popup(app, st);
    st.resume = None;
    detach_magnet_stream(app, st);
    if let Some(mpv) = st.mpv.as_ref() {
        let _ = mpv.stop();
    }
    st.current = None;
    st.loaded = None;
    st.has_video = false;
    st.last_eof = false;
    st.seek_guard = None;
    app.set_has_video(false);
    app.set_current_index(-1);
    app.set_progress(0.0);
    app.set_time_text("00:00 / 00:00".into());
    app.set_is_playing(false);
    app.set_window_title("海湾播放器".into());
    if let Some(h) = st.mpv_hwnd {
        unsafe { win32::ShowWindow(h, win32::SW_HIDE) };
        st.shown = false;
    }
}

/// 把文件追加进播放列表；`play_first_new` 为真时立即播放第一个新增的文件
pub fn add_files(app: &AppWindow, st: &mut PlayerState, paths: Vec<PathBuf>, play_first_new: bool) {
    let start = st.playlist.len();
    for p in paths {
        let p = to_abs(p);
        if p.is_file() {
            st.playlist.push(p);
        }
    }
    if st.playlist.len() == start {
        return;
    }
    refresh_playlist(st);
    if play_first_new || st.current.is_none() {
        load_index(app, st, start);
    }
}

/// 单窗口模式收到外部双击文件：插入到当前播放项之后（已在列表则复用不重复插入），并立即切过去播放
pub fn insert_and_play_files(app: &AppWindow, st: &mut PlayerState, paths: Vec<PathBuf>) {
    let incoming: Vec<PathBuf> = paths.into_iter().map(to_abs).filter(|p| p.is_file()).collect();
    if incoming.is_empty() {
        return;
    }
    let mut pos = st
        .current
        .filter(|i| *i < st.playlist.len())
        .map(|i| i + 1)
        .unwrap_or(st.playlist.len());
    let mut first_target: Option<usize> = None;
    for p in incoming {
        if let Some(found) = crate::single_instance::find_existing_index(&st.playlist, &p) {
            if first_target.is_none() {
                first_target = Some(found);
            }
        } else {
            let at = pos;
            st.playlist.insert(at, p);
            st.current = crate::single_instance::shift_index_after_insert(st.current, at);
            st.loaded = crate::single_instance::shift_index_after_insert(st.loaded, at);
            if first_target.is_none() {
                first_target = Some(at);
            }
            pos += 1;
        }
    }
    refresh_playlist(st);
    if let Some(idx) = first_target {
        load_index(app, st, idx);
    }
}

/// 把主窗口从后台/最小化唤到前台并激活
pub fn bring_to_front(app: &AppWindow, st: &mut PlayerState) {
    if st.window_hwnd != 0 {
        unsafe {
            // SW_RESTORE(9) 还原最小化/正常窗口；对 SW_HIDE 隐藏的窗口必须先用 SW_SHOW
            let cmd = if win32::IsWindowVisible(st.window_hwnd) != 0 { 9 } else { win32::SW_SHOW };
            crate::win32::ShowWindow(st.window_hwnd, cmd);
            crate::win32::SetForegroundWindow(st.window_hwnd);
        }
    }
    crate::state::mark_activity(app, st);
}

/// 上一首 / 下一首（列表循环模式下首尾回绕）
pub fn step_playlist(app: &AppWindow, st: &mut PlayerState, forward: bool) {
    let n = st.playlist.len();
    let loop_list = st.settings.loop_mode == crate::settings::LoopMode::List;
    let target = match st.current {
        Some(i) if !forward && i > 0 => Some(i - 1),
        Some(0) if !forward && loop_list && n > 0 => Some(n - 1),
        Some(i) if forward && i + 1 < n => Some(i + 1),
        Some(_) if forward && loop_list && n > 0 => Some(0),
        None if n > 0 => Some(0),
        _ => None,
    };
    if let Some(t) = target {
        load_index(app, st, t);
    }
}

/// 移除播放列表指定项；若移除的是正在播放的项则自动接续或停止
pub fn remove_playlist_item(app: &AppWindow, st: &mut PlayerState, idx: usize) {
    if idx >= st.playlist.len() {
        return;
    }
    let was_current = st.current == Some(idx);
    st.playlist.remove(idx);
    if let Some(loaded) = st.loaded {
        if idx < loaded {
            st.loaded = Some(loaded - 1);
        }
    }
    if let Some(cur) = st.current {
        if idx < cur {
            st.current = Some(cur - 1);
            app.set_current_index((cur - 1) as i32);
        }
    }
    if was_current {
        refresh_playlist(st);
        if idx < st.playlist.len() {
            st.loaded = None;
            load_index(app, st, idx);
        } else {
            stop_playback(app, st);
        }
        return;
    }
    refresh_playlist(st);
}

pub fn clear_playlist(app: &AppWindow, st: &mut PlayerState) {
    stop_playback(app, st);
    st.playlist.clear();
    refresh_playlist(st);
}

/// 关窗请求决策：有活跃磁力任务则进入后台驻留（隐藏窗口不销毁 HWND），否则正常关窗退出
pub fn on_close_request(app: &AppWindow, st: &mut PlayerState) -> slint::CloseRequestResponse {
    if st.magnet_downloading {
        enter_background(app, st);
        slint::CloseRequestResponse::KeepWindowShown
    } else {
        slint::CloseRequestResponse::HideWindow
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::ComponentHandle;

    #[test]
    fn magnet_residency_hides_keeps_hwnd_and_wake_restores() {
        // 在真实 Slint 事件循环内跨多拍验证：关窗进入后台后，事件循环在随后的很多拍里仍然存活、
        // HWND 未销毁且原生隐藏、托盘存在、逻辑 KeepAlive 保持；随后唤醒恢复可见，再手动停止退出。
        // 若退回到 app.hide() 释放 KeepAlive 导致 quit_event_loop 的行为，事件循环会在第 1 拍前就退出，
        // 下面最终对 `steps == 7` 的断言即失败，从而捕获该回归。
        use std::cell::{Cell, RefCell};
        use std::rc::Rc;

        let app = AppWindow::new().expect("create AppWindow");
        let st = Rc::new(RefCell::new(PlayerState::new(Vec::new())));
        let err: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
        let steps = Rc::new(Cell::new(0u32));

        // 看门狗：万一逻辑未推进也未主动退出，4 秒后强制结束测试事件循环
        let watchdog = slint::Timer::default();
        {
            let err_c = err.clone();
            let steps_c = steps.clone();
            watchdog.start(slint::TimerMode::SingleShot, Duration::from_secs(4), move || {
                if steps_c.get() < 7 && err_c.borrow().is_none() {
                    *err_c.borrow_mut() = Some(format!(
                        "event loop exited early or stalled at residency step {} (expected 7)",
                        steps_c.get()
                    ));
                }
                let _ = slint::quit_event_loop();
            });
        }

        let timer = slint::Timer::default();
        {
            let weak_app = app.as_weak();
            let st_c = st.clone();
            let err_c = err.clone();
            let steps_c = steps.clone();
            timer.start(slint::TimerMode::Repeated, Duration::from_millis(80), move || {
                if steps_c.get() >= 7 {
                    return;
                }
                let Some(app) = weak_app.upgrade() else {
                    *err_c.borrow_mut() = Some("app dropped".into());
                    let _ = slint::quit_event_loop();
                    return;
                };
                let cur = steps_c.get();
                let check = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut s = st_c.borrow_mut();
                    match cur {
                        0 => {
                            s.window_hwnd = get_hwnd(&app).unwrap_or(0);
                            assert_ne!(s.window_hwnd, 0, "native HWND must exist inside event loop");
                            // 静默测试：先把窗口移到所有显示器之外再 show，不出现在屏幕、不抢前台焦点
                            unsafe {
                                win32::SetWindowPos(
                                    s.window_hwnd, 0, -30000, -30000, 0, 0,
                                    win32::SWP_NOSIZE | win32::SWP_NOZORDER | win32::SWP_NOACTIVATE,
                                );
                            }
                            app.show().expect("show window before close test");
                            assert!(app.window().is_visible(), "window visible after app.show()");
                            assert_eq!(on_close_request(&app, &mut s), slint::CloseRequestResponse::HideWindow);
                            assert!(!s.bg_resident);

                            // 手动暂停的下载任务不算「正在下载」：关窗不驻留，缓存与条目保留
                            s.magnet_tasks.push(MagnetTask {
                                req: 0,
                                hash: String::new(),
                                magnet: String::new(),
                                title: "paused.mp4".into(),
                                status: MagnetStatus::Paused,
                                loaded: 0,
                                total: 100,
                                speed_bps: 0,
                                error: String::new(),
                                local_path: None,
                                cache_dir: None,
                                stream_url: None,
                                active: true,
                            });
                            refresh_magnet_tasks(&app, &mut s);
                            assert!(!s.magnet_downloading, "paused task must not trigger background residency");
                            assert_eq!(on_close_request(&app, &mut s), slint::CloseRequestResponse::HideWindow);

                            // 有磁力任务：进入后台驻留，原生 HWND 隐藏但 Slint 逻辑仍可见（KeepAlive 不释放）
                            let tray = crate::tray::TrayIcon::new().expect("create TrayIcon");
                            s.tray = Some(tray);
                            s.magnet_downloading = true;
                            s.magnet_progress_text = "35%".into();
                            assert_eq!(on_close_request(&app, &mut s), slint::CloseRequestResponse::KeepWindowShown);
                            assert!(s.bg_resident);
                            let hwnd = s.window_hwnd;
                            assert_eq!(unsafe { win32::IsWindow(hwnd) }, 1, "HWND destroyed on resident close");
                            assert_eq!(unsafe { win32::IsWindowVisible(hwnd) }, 0, "resident window not hidden");
                            assert!(app.window().is_visible(), "Slint logical visibility must stay true");
                        }
                        1..=5 => {
                            // 后续独立事件循环轮次：若发生 KeepAlive 归零自动退出，根本走不到这些拍
                            assert!(s.bg_resident && s.magnet_downloading, "bg_resident lost at step {cur}");
                            let hwnd = s.window_hwnd;
                            assert_eq!(unsafe { win32::IsWindow(hwnd) }, 1, "HWND destroyed at step {cur}");
                            assert_eq!(unsafe { win32::IsWindowVisible(hwnd) }, 0, "window became visible at step {cur}");
                            assert!(app.window().is_visible(), "logical visibility lost at step {cur}");
                        }
                        6 => {
                            wake_from_background_quiet(&app, &mut s);
                            assert!(!s.bg_resident);
                            assert_eq!(unsafe { win32::IsWindowVisible(s.window_hwnd) }, 1, "woken window not visible");
                            assert_eq!(unsafe { win32::IsWindow(s.window_hwnd) }, 1);

                            // 再次进入驻留再停止任务：stop_magnet_task 隐藏托盘、清空标志
                            assert_eq!(on_close_request(&app, &mut s), slint::CloseRequestResponse::KeepWindowShown);
                            assert!(s.bg_resident);
                            stop_magnet_task(&app, &mut s);
                            assert!(!s.magnet_downloading && !s.bg_resident);
                        }
                        _ => {}
                    }
                }));
                crate::tray::hide_tray(&mut st_c.borrow_mut());
                if let Err(e) = check {
                    let msg = e
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_else(|| "unknown panic".into());
                    *err_c.borrow_mut() = Some(msg);
                    let _ = app.hide();
                    let _ = slint::quit_event_loop();
                    return;
                }
                steps_c.set(cur + 1);
                if cur == 6 {
                    let _ = app.hide();
                    let _ = slint::quit_event_loop();
                }
            });
        }

        slint::run_event_loop_until_quit().expect("run test event loop");
        drop(timer);
        drop(watchdog);
        drop(app);
        assert!(err.borrow().is_none(), "lifecycle check failed: {:?}", *err.borrow());
        assert_eq!(steps.get(), 7, "must complete all lifecycle steps across multiple event loop turns");
    }
}
