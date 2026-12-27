//! 100ms 主循环：初始化、事件轮询、几何裁剪校正、界面同步与自动连播。

use std::time::{Duration, Instant};

use slint::ComponentHandle;

use crate::adjust::apply_sub_pos;
use crate::menu::{open_context_menu, sync_ab_markers};
use crate::mpv::Mpv;
use crate::player::{
    add_files, close_popup, get_hwnd, load_index, play_stream, show_notice, stop_playback,
};
use crate::settings::{apply_settings, sync_settings, SETTINGS_SYNC_INTERVAL, LoopMode};
use crate::state::{
    mark_activity, set_cursor_visible, ClipState, PlayerState, BAR_HEIGHT, FS_BAR_IDLE,
    MAGNET_RESERVE, PANEL_WIDTH,
};
use crate::store::record_current_history;
use crate::torrent::TorrentEvent;
use crate::util::{fmt_size, fmt_speed, fmt_time};
use crate::{win32, AppWindow};

/// 从 mpv 读到的一帧状态快照（避免与 &mut PlayerState 的借用冲突）
struct MpvInfo {
    dur: f64,
    pos: Option<f64>,
    paused: bool,
    eof: bool,
    vol: f64,
    muted: bool,
    spd: f64,
    title: Option<String>,
}

/// 找到 mpv 嵌入后创建的“mpv”子窗口
fn find_mpv_child(parent: isize) -> Option<isize> {
    let class: Vec<u16> = "mpv\0".encode_utf16().collect();
    let h = unsafe { win32::FindWindowExW(parent, 0, class.as_ptr(), std::ptr::null()) };
    if h != 0 {
        return Some(h);
    }
    let h = unsafe { win32::FindWindowExW(parent, 0, std::ptr::null(), std::ptr::null()) };
    if h != 0 { Some(h) } else { None }
}

/// 100ms 定时器入口：各阶段严格按顺序执行，互不嵌套
pub fn tick(app: &AppWindow, st: &mut PlayerState) {
    if !init_window_and_mpv(app, st) {
        return;
    }
    handle_dropped_files_and_right_click(app, st);
    update_notice_and_history_timer(app, st);
    handle_torrent_events(app, st);
    load_pending_item_and_resume(app, st);
    update_fullscreen_bar_visibility(app, st);
    sync_mpv_window_geometry(app, st);

    let Some(info) = read_mpv_info(st) else { return };
    sync_playback_to_ui(app, st, &info);
    handle_eof(app, st, info.eof);
}

/// 1) 首次拿到窗口句柄后开启拖放/设置图标、创建 mpv 实例。返回 mpv 是否就绪。
fn init_window_and_mpv(app: &AppWindow, st: &mut PlayerState) -> bool {
    if st.window_hwnd == 0 {
        if let Some(hwnd) = get_hwnd(app) {
            st.window_hwnd = hwnd;
            win32::enable_file_drop(hwnd);
            // 从 exe 内嵌资源（组图标 ID=1）设置窗口标题栏图标
            unsafe {
                let hinst = win32::GetModuleHandleW(std::ptr::null());
                let name = 1usize as *const u16; // MAKEINTRESOURCE(1)
                let hbig = win32::LoadImageW(hinst, name, win32::IMAGE_ICON, 32, 32, 0);
                let hsmall = win32::LoadImageW(hinst, name, win32::IMAGE_ICON, 16, 16, 0);
                if hbig != 0 {
                    win32::SendMessageW(hwnd, win32::WM_SETICON, win32::ICON_BIG, hbig);
                }
                if hsmall != 0 {
                    win32::SendMessageW(hwnd, win32::WM_SETICON, win32::ICON_SMALL, hsmall);
                }
            }
        }
    }
    if st.mpv.is_none() && !st.mpv_failed && st.window_hwnd != 0 {
        match Mpv::new(st.window_hwnd) {
            Ok(m) => {
                st.mpv = Some(m);
                apply_settings(app, st);
            }
            Err(e) => {
                st.mpv_failed = true;
                app.set_status_text(format!("libmpv 初始化失败：{e}").into());
            }
        }
    }
    st.mpv.is_some()
}

/// 2) 处理拖进窗口的文件与右键总菜单请求
fn handle_dropped_files_and_right_click(app: &AppWindow, st: &mut PlayerState) {
    let dropped = win32::take_dropped_files();
    if !dropped.is_empty() {
        add_files(app, st, dropped, true);
    }

    if st.window_hwnd != 0 {
        if let Some((rx, _)) = win32::take_right_click(st.window_hwnd) {
            mark_activity(app, st);
            if app.get_popup_open() {
                close_popup(app, st);
            } else {
                st.popup_nav.clear();
                let scale = app.window().scale_factor().max(0.01);
                open_context_menu(app, st, (rx as f32 / scale) - 20.0);
            }
        }
    }
}

/// 2.3) 临时提示到期清除 + 每 10 秒落一次播放历史
fn update_notice_and_history_timer(app: &AppWindow, st: &mut PlayerState) {
    if let Some(until) = st.notice_until {
        if Instant::now() >= until {
            st.notice_until = None;
            if !app.get_notice().is_empty() {
                app.set_notice("".into());
            }
        }
    }
    if st.last_hist_save.elapsed() >= Duration::from_secs(10) {
        st.last_hist_save = Instant::now();
        record_current_history(st);
    }
}

/// 2.5) 磁力引擎事件：状态文字 / 就绪后开始播放 / 失败提示 / 缓冲进度
fn handle_torrent_events(app: &AppWindow, st: &mut PlayerState) {
    let mut torrent_events: Vec<TorrentEvent> = Vec::new();
    if let Some(t) = st.torrent.as_ref() {
        while let Some(ev) = t.try_recv() {
            torrent_events.push(ev);
        }
    }
    for ev in torrent_events {
        match ev {
            TorrentEvent::Resolved { req, title, size } => {
                if req == st.torrent_req {
                    st.magnet_title = title.clone();
                    app.set_magnet_status(
                        format!("已找到视频：{title}（{}），正在缓冲…", fmt_size(size)).into(),
                    );
                }
            }
            TorrentEvent::Ready { req, title, url } => {
                if req == st.torrent_req {
                    st.magnet_title.clear();
                    app.set_magnet_open(false);
                    app.set_magnet_text("".into());
                    app.set_magnet_status("".into());
                    app.set_stream_status("缓冲中…".into());
                    play_stream(app, st, &url, &title);
                }
            }
            TorrentEvent::Progress { req, loaded, total, speed_bps } => {
                if req == st.torrent_req {
                    let text = if total > 0 && loaded >= total {
                        "已缓存".to_string()
                    } else {
                        let pct = if total > 0 {
                            (loaded as f64 * 100.0 / total as f64).round() as u32
                        } else {
                            0
                        };
                        format!("缓冲 {pct}% · {}/s", fmt_size(speed_bps))
                    };
                    if st.streaming {
                        if app.get_stream_status().as_str() != text {
                            app.set_stream_status(text.into());
                        }
                    } else if app.get_magnet_open() {
                        // 起播门槛阶段：进度显示在磁力面板里
                        let msg = format!("正在缓冲 {} · {}", st.magnet_title, text);
                        if app.get_magnet_status().as_str() != msg {
                            app.set_magnet_status(msg.into());
                        }
                    }
                }
            }
            TorrentEvent::Failed { req, message } => {
                if req == st.torrent_req || req == 0 {
                    // 还在输入面板阶段（未开始播放）就在面板里提示；否则同时写到全局状态
                    app.set_magnet_status(message.clone().into());
                    if st.streaming {
                        // 边下边播途中失败（磁盘满、写入错误等）：停掉 mpv 并回到无视频状态
                        stop_playback(app, st);
                    }
                    app.set_status_text(format!("磁力播放失败：{message}").into());
                }
            }
        }
    }
}

/// 3) 待加载项加载、断点续播跳转与 loadfile 残留暂停态纠正
fn load_pending_item_and_resume(app: &AppWindow, st: &mut PlayerState) {
    // 当前选中项还没加载（刚启动 / mpv 刚就绪）时加载它
    if let Some(idx) = st.current {
        if st.loaded != Some(idx) {
            load_index(app, st, idx);
        }
    }

    // 断点续播：等 mpv 解析出 duration 后跳到上次位置（8 秒超时放弃）
    if let Some((idx, target, at)) = st.resume {
        if st.current != Some(idx)
            || st.loaded != Some(idx)
            || st.streaming
            || at.elapsed() > Duration::from_secs(8)
        {
            st.resume = None;
        } else {
            let dur = st.mpv.as_ref().and_then(|m| m.duration()).unwrap_or(0.0);
            if dur > 0.0 {
                if target < dur * 0.95 {
                    if let Some(mpv) = st.mpv.as_ref() {
                        let _ = mpv.seek_absolute(target);
                        let _ = mpv.set_pause(false);
                    }
                    st.seek_guard = Some((target, Instant::now()));
                    app.set_time_text(format!("{} / {}", fmt_time(target), fmt_time(dur)).into());
                    show_notice(app, st, &format!("已从 {} 断点续播", fmt_time(target)));
                }
                st.resume = None;
            }
        }
    }

    // mpv 的 loadfile 是异步的：刚加载完时可能还停留在上一文件/空文件的
    // EOF 暂停态（pause=yes, eof-reached=yes, time-pos≈0），此时单次 set_pause(false)
    // 会被随后的加载流程覆盖，导致视频停在 00:00 不动。这里持续纠正，直到真正开始播放。
    if st.has_video {
        if let Some(mpv) = st.mpv.as_ref() {
            if mpv.eof_reached() && mpv.time_pos().unwrap_or(0.0) < 0.5 {
                let _ = mpv.set_pause(false);
            }
        }
    }
}

/// 4) 全屏控制栏自动显隐：光标移动或按键 → 显示并重新计时；播放中 3 秒无操作 → 隐藏
fn update_fullscreen_bar_visibility(app: &AppWindow, st: &mut PlayerState) {
    let mut pt = win32::Point::default();
    if unsafe { win32::GetCursorPos(&mut pt) } != 0 && (pt.x, pt.y) != st.last_cursor {
        st.last_cursor = (pt.x, pt.y);
        if st.fullscreen {
            mark_activity(app, st);
        }
    }
    if st.fullscreen {
        let paused_or_eof = st
            .mpv
            .as_ref()
            .map(|m| m.pause().unwrap_or(false) || m.eof_reached())
            .unwrap_or(true);
        // 弹出菜单展开时保持控制栏可见，避免菜单还开着就被自动隐藏覆盖
        let show = paused_or_eof
            || app.get_speed_menu_open()
            || app.get_popup_open()
            || app.get_magnet_open()
            || st.last_activity.elapsed() < FS_BAR_IDLE;
        if show != st.bar_visible {
            st.bar_visible = show;
            app.set_bar_visible(show);
        }
    } else if !st.bar_visible {
        st.bar_visible = true;
        app.set_bar_visible(true);
    }
    // 鼠标指针随全屏控制栏一起显隐；窗口模式或控制栏显示时始终可见
    set_cursor_visible(st.bar_visible, st);
}

/// 5) 定位 mpv 子窗口：尺寸恒定（只扣侧栏，不扣控制栏/菜单），底部用 SetWindowRgn 裁剪、
///    弹出菜单只挖自身矩形孔，避免控制栏显隐导致画面缩放跳动。
/// 弹出菜单矩形换算为 mpv 子窗口物理像素孔位（四向外扩 2px 兼容圆角）
fn menu_hole_px(x: f32, y: f32, w: f32, h: f32, scale: f32) -> (i32, i32, i32, i32) {
    (
        (x * scale).round() as i32 - 2,
        (y * scale).round() as i32 - 2,
        ((x + w) * scale).round() as i32 + 2,
        ((y + h) * scale).round() as i32 + 2,
    )
}

fn sync_mpv_window_geometry(app: &AppWindow, st: &mut PlayerState) {
    let scale = app.window().scale_factor();
    let bar_clip_px = if !st.fullscreen || st.bar_visible {
        (BAR_HEIGHT * scale).round() as i32
    } else {
        0
    };
    // 磁力面板接近全宽，仍走整条底部裁剪；弹出菜单与倍速菜单只裁控制栏 + 挖自身矩形孔
    let clip_px = if app.get_magnet_open() {
        (MAGNET_RESERVE * scale).round() as i32
    } else {
        bar_clip_px
    };
    st.panel_px = if st.playlist_open && !st.fullscreen {
        (PANEL_WIDTH * scale).round() as i32
    } else {
        0
    };

    if st.mpv_hwnd.is_none() {
        if let Some(h) = find_mpv_child(st.window_hwnd) {
            // 有视频之前先隐藏，露出 Slint 画的提示文字；
            // 禁用子窗口，避免点击视频时焦点/鼠标被 mpv 抢走导致快捷键失效
            unsafe {
                win32::ShowWindow(h, win32::SW_HIDE);
                win32::EnableWindow(h, 0);
            }
            st.mpv_hwnd = Some(h);
            st.shown = false;
        }
    }
    let Some(h) = st.mpv_hwnd else { return };

    // 注意：mpv 在加载/切换视频时可能把自己的子窗口重置成整个客户区，
    // 所以每次都对比实际尺寸，不一致就重新摆正。
    let mut crc = win32::Rect::default();
    let mut prc = win32::Rect::default();
    if unsafe { win32::GetWindowRect(h, &mut crc) } != 0
        && unsafe { win32::GetClientRect(st.window_hwnd, &mut prc) } != 0
    {
        let cw = (prc.right - prc.left - st.panel_px).max(1);
        let ch = (prc.bottom - prc.top).max(1);
        if crc.right - crc.left != cw || crc.bottom - crc.top != ch {
            unsafe {
                win32::SetWindowPos(h, 0, 0, 0, cw, ch, win32::SWP_NOZORDER | win32::SWP_NOACTIVATE);
            }
        }
        // 弹出菜单 / 倍速菜单只挖自身矩形的物理像素孔，周围画面保持完整可见
        let hole: Option<(i32, i32, i32, i32)> = if app.get_magnet_open() {
            None
        } else if app.get_popup_open() {
            Some(menu_hole_px(
                app.get_popup_x(),
                app.get_popup_y(),
                app.get_popup_width(),
                app.get_popup_height(),
                scale,
            ))
        } else if app.get_speed_menu_open() {
            Some(menu_hole_px(
                app.get_speed_menu_x(),
                app.get_speed_menu_y(),
                app.get_speed_menu_w(),
                app.get_speed_menu_h(),
                scale,
            ))
        } else {
            None
        };
        // 按实际宽高 + 裁剪高度 + 孔位缓存，窗口缩放或菜单开关/移动时重设区域
        let clip = ClipState { w: cw, h: ch, bottom_clip: clip_px, hole };
        if st.last_clip != clip {
            st.last_clip = clip;
            win32::set_window_clip(h, cw, ch, clip_px, hole);
            // 底部裁剪会切掉画面底边（字幕默认位置也在那里）：按可见高度上调 sub-pos；
            // 弹出菜单只挖局部孔时，字幕仍按控制栏底边定位，不跟着菜单顶跑到屏幕上方
            let sub_ref_clip = if hole.is_some() { bar_clip_px } else { clip_px };
            st.base_sub_pos =
                (((ch - sub_ref_clip) as f32 / ch.max(1) as f32) * 100.0 - 4.0).clamp(6.0, 96.0);
            apply_sub_pos(st);
        }
    }
    if st.has_video && !st.shown {
        unsafe { win32::ShowWindow(h, win32::SW_SHOW) };
        st.shown = true;
    }
}

fn read_mpv_info(st: &PlayerState) -> Option<MpvInfo> {
    let mpv = st.mpv.as_ref()?;
    Some(MpvInfo {
        dur: mpv.duration().unwrap_or(0.0),
        pos: mpv.time_pos(),
        paused: mpv.pause().unwrap_or(false),
        eof: mpv.eof_reached(),
        vol: mpv.volume().unwrap_or(80.0),
        muted: mpv.mute().unwrap_or(false),
        spd: mpv.speed().unwrap_or(1.0),
        title: mpv.media_title(),
    })
}

/// 6) 把 mpv 快照同步到界面属性与定期设置回读
fn sync_playback_to_ui(app: &AppWindow, st: &mut PlayerState, info: &MpvInfo) {
    let playing = info.pos.is_some() && !info.paused && !info.eof;
    if app.get_is_playing() != playing {
        app.set_is_playing(playing);
    }

    if info.dur > 0.0 {
        let p = info.pos.unwrap_or(0.0).clamp(0.0, info.dur);
        // 刚跳转的一小段时间内忽略旧的 time-pos（除非已经接近目标），防止进度条回跳
        let stale = match st.seek_guard {
            Some((target, at)) => {
                if (p - target).abs() <= 0.5 || at.elapsed() >= Duration::from_millis(800) {
                    st.seek_guard = None;
                    false
                } else {
                    true
                }
            }
            None => false,
        };
        if !stale {
            if !st.seek_dragging {
                let prog = (p / info.dur) as f32;
                if (app.get_progress() - prog).abs() > 0.0005 {
                    app.set_progress(prog);
                }
            }
            let text = format!("{} / {}", fmt_time(p), fmt_time(info.dur));
            if app.get_time_text().as_str() != text {
                app.set_time_text(text.into());
            }
        }
    }

    let vol = info.vol as f32;
    if (app.get_volume() - vol).abs() > 0.5 {
        app.set_volume(vol);
    }
    if app.get_muted() != info.muted {
        app.set_muted(info.muted);
    }
    st.muted = info.muted;

    let spd = info.spd as f32;
    if (app.get_speed() - spd).abs() > 0.001 {
        app.set_speed(spd);
        app.set_speed_text(fmt_speed(spd as f64).into());
    }

    // 磁力流播放时标题用解析出的文件名（mpv 对 http 流的 media-title 不可靠），不覆盖
    if !st.streaming {
        if let Some(t) = &info.title {
            let title = format!("海湾播放器 - {t}");
            if app.get_window_title().as_str() != title {
                app.set_window_title(title.into());
            }
        }
    }

    sync_ab_markers(app, st);

    // 定期回读 mpv 与状态里的调节参数，有变化即原子写入 settings.txt
    if st.last_settings_sync.elapsed() >= SETTINGS_SYNC_INTERVAL {
        st.last_settings_sync = Instant::now();
        sync_settings(st);
    }
}

/// 7) 播放结束：按循环模式重播或自动下一首
fn handle_eof(app: &AppWindow, st: &mut PlayerState, eof: bool) {
    if !eof {
        st.last_eof = false;
        return;
    }
    let cooldown_ok = st.eof_cooldown.map(|t| Instant::now() >= t).unwrap_or(true);
    if st.last_eof || !cooldown_ok {
        return;
    }
    st.last_eof = true;
    match st.settings.loop_mode {
        LoopMode::Single => restart_current(st),
        LoopMode::List => {
            if st.playlist.len() <= 1 {
                restart_current(st);
            } else {
                let next = st.current.map(|c| (c + 1) % st.playlist.len()).unwrap_or(0);
                load_index(app, st, next);
            }
        }
        LoopMode::Sequential => {
            if let Some(cur) = st.current {
                if cur + 1 < st.playlist.len() {
                    load_index(app, st, cur + 1);
                }
            }
        }
    }
}

fn restart_current(st: &mut PlayerState) {
    if let Some(mpv) = st.mpv.as_ref() {
        let _ = mpv.seek_absolute(0.0);
        let _ = mpv.set_pause(false);
    }
    st.last_eof = false;
    st.eof_cooldown = Some(Instant::now() + Duration::from_millis(1200));
}

#[cfg(test)]
mod tests {
    use super::menu_hole_px;

    #[test]
    fn hole_rect_scales_with_margin() {
        // 100,100 起 200x100，1.5x 缩放，四向外扩 2px
        assert_eq!(menu_hole_px(100.0, 100.0, 200.0, 100.0, 1.5), (148, 148, 452, 302));
    }
}
