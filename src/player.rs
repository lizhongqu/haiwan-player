//! 播放会话操作：加载/停止/切歌、磁力流接入、播放列表同步、截图、提示与菜单关闭状态。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, SharedString};

use crate::state::PlayerState;
use crate::store::{file_name_of, record_current_history, save_playlist};
use crate::util::to_abs;
use crate::{win32, AppWindow, PlaylistItem};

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

/// 停止当前磁力流播放/解析（切回本地文件、停止播放或退出时调用）
pub fn stop_streaming(app: &AppWindow, st: &mut PlayerState) {
    if st.streaming || st.torrent_req != 0 {
        // 递增请求号，让仍在途中的旧事件全部失效
        st.torrent_req = st.torrent_req.wrapping_add(1);
        if let Some(t) = st.torrent.as_ref() {
            t.stop();
        }
    }
    st.streaming = false;
    if !app.get_stream_status().is_empty() {
        app.set_stream_status("".into());
    }
}

/// 开始播放磁力流：不进播放列表（避免重启后失效），清空当前选中项直接播本地流地址
pub fn play_stream(app: &AppWindow, st: &mut PlayerState, url: &str, title: &str) {
    close_popup(app, st);
    let Some(mpv) = st.mpv.as_ref() else { return };
    st.current = None;
    st.loaded = None;
    st.streaming = true;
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
    // 切到本地文件前，先停掉可能正在进行的磁力流播放
    stop_streaming(app, st);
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
    stop_streaming(app, st);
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
