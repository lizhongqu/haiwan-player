//! 100ms 主循环：初始化、事件轮询、几何裁剪校正、界面同步与自动连播。

use std::time::{Duration, Instant};

use slint::winit_030::WinitWindowAccessor;
use slint::ComponentHandle;

use crate::adjust::apply_sub_pos;
use crate::menu::{open_context_menu, sync_ab_markers};
use crate::mpv::Mpv;
use crate::player::{
    add_files, bring_to_front, close_popup, get_hwnd, insert_and_play_files, load_index,
    play_archived_path, play_stream, refresh_magnet_tasks, save_magnet_records_from_state,
    show_notice, stop_playback, wake_from_background,
};
use crate::settings::{apply_settings, sync_settings, SETTINGS_SYNC_INTERVAL, LoopMode};
use crate::state::{
    mark_activity, set_cursor_visible, ClipState, MagnetStatus, PendingArchive, PlayerState,
    BAR_HEIGHT, FS_BAR_IDLE, FS_PANEL_MARGIN, FS_PANEL_TOP, FS_PANEL_WIDTH, MAGNET_RESERVE,
    PANEL_WIDTH,
};
use crate::store::{archive_video, clean_cache_subdir, file_name_of, record_current_history};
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

/// 找到 mpv 嵌入后创建的“mpv”子窗口（只认类名 "mpv"，避免误操作其它子窗口）
fn find_mpv_child(parent: isize) -> Option<isize> {
    let class: Vec<u16> = "mpv\0".encode_utf16().collect();
    let h = unsafe { win32::FindWindowExW(parent, 0, class.as_ptr(), std::ptr::null()) };
    if h != 0 { Some(h) } else { None }
}

/// 100ms 定时器入口：各阶段严格按顺序执行，互不嵌套
pub fn tick(app: &AppWindow, st: &mut PlayerState) {
    // 后台驻留态：窗口与 mpv 保持隐藏，只维护磁力任务、托盘与外部唤醒，不读 mpv 属性省 CPU
    if st.bg_resident {
        handle_torrent_events(app, st);
        process_pending_archive(app, st);
        update_notice_and_history_timer(app, st);
        sync_tray(st);

        let batches = crate::single_instance::take_pending_batches();
        if !batches.is_empty() {
            wake_from_background(app, st);
            for batch in batches {
                if batch.is_empty() {
                    bring_to_front(app, st);
                } else {
                    insert_and_play_files(app, st, batch);
                    bring_to_front(app, st);
                }
            }
            return;
        }

        if !st.magnet_downloading && !st.magnet_dl_paused && st.pending_archive.is_none() {
            // 驻留期间磁力任务已下完并归档（或出错/被外部结束）：撤托盘并退出后台
            if let Some(t) = st.torrent.as_ref() {
                t.stop();
            }
            crate::tray::hide_tray(st);
            let _ = slint::quit_event_loop();
        }
        return;
    }

    let mpv_was_ready = st.mpv.is_some();
    if !init_window_and_mpv(app, st) {
        // mpv 尚未就绪时也要处理已到达的转发文件；冷启动未亮窗前不显示界面
        handle_dropped_files_and_right_click(app, st);
        maybe_reveal_initial_window(app, st);
        return;
    }
    let just_inited_mpv = !mpv_was_ready && st.mpv.is_some();

    handle_dropped_files_and_right_click(app, st);
    update_notice_and_history_timer(app, st);
    handle_torrent_events(app, st);
    process_pending_archive(app, st);
    let just_loaded = if just_inited_mpv {
        false
    } else {
        load_pending_item_and_resume(app, st)
    };
    // 必须先于几何校正：同步全屏状态与 bar_visible 后，同一拍就能按最终结果裁剪，消除一拍滞后
    update_fullscreen_bar_visibility(app, st);
    sync_mpv_window_geometry(app, st);

    if !st.initial_revealed {
        // 冷启动“先备好再亮窗”：主窗口一直隐藏，mpv 就绪并留出解码/首帧时间后才一次性显示
        maybe_reveal_initial_window(app, st);
        return;
    }

    sync_tray(st);

    // 刚初始化 mpv 或刚发 loadfile 的这一拍不立即读 mpv 属性：
    // 此时 mpv 核心正持锁初始化 D3D11/解码器，同步 get_property 会卡住 UI 线程，先让出一拍画界面。
    if just_inited_mpv || just_loaded {
        return;
    }
    // 起播/切播后前 3 秒降低属性轮询频率到 250ms，减轻 mpv 核心锁争抢
    if st.mpv_busy_until.map(|t| Instant::now() < t).unwrap_or(false)
        && st.last_info_poll.elapsed() < Duration::from_millis(250)
    {
        return;
    }
    st.last_info_poll = Instant::now();

    let Some(info) = read_mpv_info(st) else { return };
    sync_playback_to_ui(app, st, &info);
    handle_eof(app, st, info.eof);
}

/// 冷启动两段式亮窗：
/// 第一段先保持窗口隐藏备好 mpv；就绪后把窗口移到屏幕外 (-30000) 亮出（visible=true 但用户完全看不见），
/// 让 Slint 软件渲染器按常规事件循环完整跑完首帧重绘与 softbuffer BitBlt 呈现；
/// 第二段在屏幕外绘制满 350ms 后才把窗口移回原位——因为 softbuffer 按脏区域 BitBlt，先 show 再重绘会有一段
/// alpha=0 的透明中间帧（透出后方窗口），屏幕外预热后移回屏幕即可保证第一帧就是完整实心界面。
fn maybe_reveal_initial_window(app: &AppWindow, st: &mut PlayerState) {
    if st.initial_revealed {
        return;
    }

    // 第二阶段：屏幕外预热完成，移回屏幕原位
    if st.reveal_stage == 1 {
        let warm_done = st
            .reveal_offscreen_at
            .map(|t| t.elapsed() >= Duration::from_millis(350))
            .unwrap_or(true);
        if !warm_done {
            app.window().request_redraw();
            return;
        }
        let (ox, oy) = st.reveal_restore_pos;
        if st.window_hwnd != 0 {
            unsafe {
                win32::SetWindowPos(
                    st.window_hwnd, 0, ox, oy, 0, 0,
                    win32::SWP_NOSIZE | win32::SWP_NOZORDER | win32::SWP_NOACTIVATE,
                );
                // 恢复一次不透明深色底兜底（任何尚未覆盖像素都是深色 #14161a 而非透明）
                win32::RedrawWindow(
                    st.window_hwnd, std::ptr::null(), 0,
                    win32::RDW_INVALIDATE | win32::RDW_ERASE | win32::RDW_ALLCHILDREN,
                );
            }
        }
        st.initial_revealed = true;
        st.reveal_stage = 2;
        app.window().request_redraw();
        if st.window_hwnd != 0 {
            unsafe { win32::SetForegroundWindow(st.window_hwnd) };
        }
        return;
    }

    // 第一阶段：判断 mpv 是否已备妥
    let total_elapsed = st.started_at.elapsed();
    if total_elapsed < Duration::from_millis(250) {
        return;
    }
    if st.mpv.is_none() && !st.mpv_failed {
        if total_elapsed < Duration::from_secs(8) {
            return;
        }
    } else if st.mpv.is_some() {
        let init_elapsed = st.mpv_init_done_at.map(|t| t.elapsed()).unwrap_or_default();
        let waiting_first_item = st.has_video && !st.streaming;
        if waiting_first_item {
            let playing_now = st
                .mpv
                .as_ref()
                .map(|m| m.time_pos().unwrap_or(0.0) > 0.0)
                .unwrap_or(false);
            if !playing_now && init_elapsed < Duration::from_millis(900) && total_elapsed < Duration::from_secs(5) {
                return;
            }
        } else if init_elapsed < Duration::from_millis(150) && total_elapsed < Duration::from_secs(5) {
            return;
        }
    }

    sync_mpv_window_geometry(app, st);
    let mut rc = win32::Rect::default();
    if st.window_hwnd != 0 {
        if unsafe { win32::GetWindowRect(st.window_hwnd, &mut rc) } == 0 {
            return;
        }
        st.reveal_restore_pos = (rc.left, rc.top);
        // 先移到所有显示器之外的坐标再 show，确保 DWM 亮出窗口时不落在任何屏幕上
        unsafe {
            win32::SetWindowPos(
                st.window_hwnd, 0, rc.left - 30000, rc.top - 30000, 0, 0,
                win32::SWP_NOSIZE | win32::SWP_NOZORDER | win32::SWP_NOACTIVATE,
            );
        }
    }
    if app.show().is_ok() {
        st.reveal_stage = 1;
        st.reveal_offscreen_at = Some(Instant::now());
        app.window().request_redraw();
        if st.window_hwnd != 0 {
            unsafe {
                win32::InvalidateRect(st.window_hwnd, std::ptr::null(), 1);
                win32::RedrawWindow(
                    st.window_hwnd, std::ptr::null(), 0,
                    win32::RDW_INVALIDATE | win32::RDW_ERASE | win32::RDW_ALLCHILDREN,
                );
            }
        }
    }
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
        // 冷启动窗口在亮窗前本就处于隐藏态，可直接在隐藏状态下初始化 mpv；
        // 若窗口已提前亮出（异常路径），则先让 Slint 画 350ms 背景再初始化 mpv。
        if st.initial_revealed && st.started_at.elapsed() < Duration::from_millis(350) {
            return false;
        }
        match Mpv::new(st.window_hwnd) {
            Ok(m) => {
                st.mpv = Some(m);
                st.mpv_init_done_at = Some(Instant::now());
                apply_settings(app, st);
                st.mpv_busy_until = Some(Instant::now() + Duration::from_secs(3));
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
    // 单窗口模式下，其它双击新进程转发来的文件在此复用窗口插入播放
    let batches = crate::single_instance::take_pending_batches();
    if !batches.is_empty() {
        if st.bg_resident || (!app.window().is_visible() && st.initial_revealed) {
            wake_from_background(app, st);
        } else if !app.window().is_visible() && !st.initial_revealed {
            // 冷启动还没亮窗时收到双击文件：直接亮出窗口并处理
            let _ = app.show();
            st.initial_revealed = true;
        }
    }
    for batch in batches {
        if batch.is_empty() {
            if st.reveal_stage != 1 {
                bring_to_front(app, st);
            }
        } else {
            insert_and_play_files(app, st, batch);
            if st.reveal_stage != 1 {
                bring_to_front(app, st);
            }
        }
    }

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

/// 2.5) 磁力引擎事件：常驻任务列表 / 底栏进度 / 完成归档触发 / 失败提示
fn handle_torrent_events(app: &AppWindow, st: &mut PlayerState) {
    let mut torrent_events: Vec<TorrentEvent> = Vec::new();
    if let Some(t) = st.torrent.as_ref() {
        while let Some(ev) = t.try_recv() {
            torrent_events.push(ev);
        }
    }
    let mut changed = false;
    let mut finish_req: Option<(u64, String, String, std::path::PathBuf, String, Option<f64>)> = None;
    for ev in torrent_events {
        match ev {
            TorrentEvent::Resolved { req, hash, title, size, cache_dir } => {
                if req == st.torrent_req {
                    if let Some(task) = st.magnet_tasks.iter_mut().find(|t| t.req == req) {
                        if !hash.is_empty() { task.hash = hash; }
                        if !title.is_empty() { task.title = title.clone(); }
                        if !cache_dir.is_empty() { task.cache_dir = Some(cache_dir.clone()); }
                        task.total = size;
                        task.status = MagnetStatus::Buffering;
                    }
                    st.magnet_title = title.clone();
                    if st.magnet_autoplay {
                        app.set_magnet_status(
                            format!("已找到视频：{title}（{}），正在缓冲…", fmt_size(size)).into(),
                        );
                    }
                    changed = true;
                }
            }
            TorrentEvent::Ready { req, hash, title, url } => {
                if req == st.torrent_req {
                    if let Some(task) = st.magnet_tasks.iter_mut().find(|t| t.req == req) {
                        task.stream_url = Some(url.clone());
                        task.status = MagnetStatus::Ready;
                        if !hash.is_empty() { task.hash = hash; }
                        if !title.is_empty() { task.title = title.clone(); }
                    }
                    st.magnet_stream_url = Some((url.clone(), title.clone()));
                    if st.magnet_autoplay && !st.bg_resident {
                        st.magnet_title.clear();
                        app.set_magnet_open(false);
                        app.set_magnet_text("".into());
                        app.set_magnet_status("".into());
                        play_stream(app, st, &url, &title);
                    } else if !st.bg_resident {
                        // 用户在缓冲阶段已切去本地视频：不抢占当前播放，磁力继续在后台缓存
                        app.set_magnet_status("磁力视频已就绪，正在后台继续缓存".into());
                    }
                    changed = true;
                }
            }
            TorrentEvent::Progress { req, hash, loaded, total, speed_bps, paused, state } => {
                if req == st.torrent_req {
                    if let Some(task) = st.magnet_tasks.iter_mut().find(|t| t.req == req) {
                        // 归档中/已完成时忽略残留进度，避免状态回退
                        if matches!(task.status, MagnetStatus::Archiving | MagnetStatus::Finished) {
                            continue;
                        }
                        task.loaded = loaded;
                        if total > 0 { task.total = total; }
                        task.speed_bps = speed_bps;
                        if !hash.is_empty() { task.hash = hash; }
                        task.status = if state == 0 {
                            MagnetStatus::Checking
                        } else if paused || state == 2 {
                            MagnetStatus::Paused
                        } else if task.stream_url.is_some() {
                            MagnetStatus::Downloading
                        } else {
                            MagnetStatus::Buffering
                        };
                    }
                    st.magnet_dl_paused = paused;
                    changed = true;
                }
            }
            TorrentEvent::Finished { req, hash, file_path } => {
                if req == st.torrent_req {
                    // 记录当前播放位置，随后停流释放句柄再归档到 downloads/
                    // 后台驻留期间窗口隐藏，不记录续播位置：下完归档后应直接退出，不在隐藏态重新加载视频
                    let resume_pos = if st.streaming && !st.bg_resident {
                        st.mpv.as_ref().and_then(|m| m.time_pos())
                    } else {
                        None
                    };
                    let (title, magnet) = st
                        .magnet_tasks
                        .iter()
                        .find(|t| t.req == req)
                        .map(|t| (t.title.clone(), t.magnet.clone()))
                        .unwrap_or_default();
                    let title = if title.is_empty() { file_name_of(&file_path) } else { title };
                    if let Some(task) = st.magnet_tasks.iter_mut().find(|t| t.req == req) {
                        task.status = MagnetStatus::Archiving;
                        task.active = false;
                        task.speed_bps = 0;
                        if !hash.is_empty() { task.hash = hash.clone(); }
                    }
                    // 完成后的自动 pause 是引擎停止做种，不是用户手动暂停，必须清掉暂停标志以便后台自动退出
                    st.magnet_dl_paused = false;
                    finish_req = Some((req, hash, title, file_path, magnet, resume_pos));
                    changed = true;
                }
            }
            TorrentEvent::Failed { req, hash, message } => {
                if req == st.torrent_req || req == 0 {
                    st.magnet_downloading = false;
                    st.magnet_autoplay = false;
                    if let Some(task) = st.magnet_tasks.iter_mut().find(|t| {
                        t.req == req || (req == 0 && t.active)
                            || (!hash.is_empty() && t.hash == hash && t.active)
                    }) {
                        task.status = MagnetStatus::Failed;
                        task.active = false;
                        task.error = message.clone();
                    }
                    changed = true;
                    if st.bg_resident {
                        continue;
                    }
                    app.set_magnet_status(message.clone().into());
                    if st.streaming {
                        stop_playback(app, st);
                    }
                    app.set_status_text(format!("磁力播放失败：{message}").into());
                }
            }
        }
    }
    if let Some((req, hash, title, file_path, magnet, resume_pos)) = finish_req {
        st.pending_archive = Some(PendingArchive {
            req,
            hash,
            title,
            magnet,
            src: file_path,
            resume_pos,
            attempts: 0,
        });
        // 停掉 BT 引擎与本地 HTTP 流服务，释放磁盘文件句柄后再归档
        if let Some(t) = st.torrent.as_ref() {
            t.stop();
        }
    }
    if changed {
        refresh_magnet_tasks(app, st);
    }
}

/// 等待文件句柄释放后把已下完的视频归档到 downloads/，并按需接续播放
fn process_pending_archive(app: &AppWindow, st: &mut PlayerState) {
    let Some(pa) = st.pending_archive.clone() else { return };
    match archive_video(&pa.src, &pa.title, &pa.hash) {
        Ok(dst) => {
            st.pending_archive = None;
            st.magnet_dl_paused = false;
            if let Some(task) = st.magnet_tasks.iter_mut().find(|t| {
                t.req == pa.req || (!pa.hash.is_empty() && t.hash == pa.hash)
            }) {
                task.status = MagnetStatus::Finished;
                task.active = false;
                task.loaded = task.total;
                task.speed_bps = 0;
                task.local_path = Some(dst.clone());
                task.stream_url = None;
                if task.magnet.is_empty() { task.magnet = pa.magnet.clone(); }
                if !pa.hash.is_empty() { task.hash = pa.hash.clone(); }
            }
            let cache_dir_name = st
                .magnet_tasks
                .iter()
                .find(|t| t.req == pa.req || (!pa.hash.is_empty() && t.hash == pa.hash))
                .and_then(|t| t.cache_dir.clone());
            if let Some(name) = cache_dir_name {
                clean_cache_subdir(&name);
            } else if !pa.hash.is_empty() {
                clean_cache_subdir(&pa.hash);
            }
            save_magnet_records_from_state(st);
            refresh_magnet_tasks(app, st);
            if !st.bg_resident {
                if let Some(pos) = pa.resume_pos {
                    // 归档完成后切到本地文件并续播原位置
                    st.streaming = false;
                    st.magnet_autoplay = false;
                    play_archived_path(app, st, dst.clone());
                    if let Some(idx) = st.current {
                        st.resume = Some((idx, pos, Instant::now()));
                    }
                }
            }
            if !st.bg_resident {
                show_notice(app, st, &format!("磁力视频已归档到 downloads/：{}", file_name_of(&dst)));
            }
        }
        Err(_) => {
            let attempts = pa.attempts + 1;
            if attempts > 40 {
                // 约 4 秒仍无法移动（文件被占用等）：保留 cache 文件不删，标失败提示
                st.pending_archive = None;
                if let Some(task) = st.magnet_tasks.iter_mut().find(|t| {
                    t.req == pa.req || (!pa.hash.is_empty() && t.hash == pa.hash)
                }) {
                    task.status = MagnetStatus::Failed;
                    task.active = false;
                    task.error = "归档失败，视频仍保留在 cache 目录".into();
                }
                refresh_magnet_tasks(app, st);
                show_notice(app, st, "归档失败：视频仍保留在 cache 目录，请稍后重试");
            } else {
                st.pending_archive = Some(PendingArchive { attempts, ..pa });
            }
        }
    }
}

/// 同步托盘图标显隐与提示文字：仅在后台隐藏驻留且仍有未完成磁力任务时显示。
/// 托盘「暂停后台下载」期间保持驻留以便用户继续或退出；若是在暂停态关窗则不驻留。
pub(crate) fn sync_tray(st: &mut PlayerState) {
    let want = st.bg_resident && (st.magnet_downloading || st.magnet_dl_paused);
    if !want {
        crate::tray::hide_tray(st);
        return;
    }
    let Some(tray) = st.tray.as_ref() else { return };
    let tip = if st.magnet_dl_paused {
        format!("海湾播放器 - 磁力缓存已暂停（{}）", st.magnet_progress_text)
    } else if st.magnet_progress_text.is_empty() {
        "海湾播放器 - 正在解析磁力链接…".to_string()
    } else {
        format!("海湾播放器 - 后台缓存磁力中（{}）", st.magnet_progress_text)
    };
    if tip != st.last_tray_tip {
        tray.set_tray_tooltip(tip.clone().into());
        st.last_tray_tip = tip;
    }
    let pause_title = if st.magnet_dl_paused { "继续后台下载" } else { "暂停后台下载" };
    tray.set_pause_title(pause_title.into());
    if !st.tray_visible {
        let _ = tray.show();
        st.tray_visible = true;
    }
}

/// 3) 待加载项加载、断点续播跳转与 loadfile 残留暂停态纠正；返回本拍是否刚发起 load_index
fn load_pending_item_and_resume(app: &AppWindow, st: &mut PlayerState) -> bool {
    // 当前选中项还没加载（刚启动 / mpv 刚就绪）时加载它
    if let Some(idx) = st.current {
        if st.loaded != Some(idx) {
            load_index(app, st, idx);
            st.mpv_busy_until = Some(Instant::now() + Duration::from_secs(3));
            return true; // 本拍不再做 eof/time-pos 同步查询，下拍再处理续播与暂停纠正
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
    false
}

/// 4) 全屏控制栏自动显隐：光标移动或按键 → 显示并重新计时；播放中 3 秒无操作 → 隐藏
fn update_fullscreen_bar_visibility(app: &AppWindow, st: &mut PlayerState) {
    // 同步外部导致的 winit 全屏状态变化，避免 st.fullscreen 与实际窗口模式脱节
    if let Some(actual_fs) = app.window().with_winit_window(|w| w.fullscreen().is_some()) {
        if actual_fs != st.fullscreen {
            st.fullscreen = actual_fs;
            app.set_fullscreen(actual_fs);
        }
    }

    let mut pt = win32::Point::default();
    if unsafe { win32::GetCursorPos(&mut pt) } != 0 && (pt.x, pt.y) != st.last_cursor {
        st.last_cursor = (pt.x, pt.y);
        if st.fullscreen {
            mark_activity(app, st);
        }
    }
    let show = if st.fullscreen {
        let paused_or_eof = st
            .mpv
            .as_ref()
            .map(|m| m.pause().unwrap_or(false) || m.eof_reached())
            .unwrap_or(true);
        // 弹出菜单展开时保持控制栏可见；全屏浮动列表展开时仍允许自动隐藏，
        // 鼠标移动/按键可唤出控制栏，点面板外或按 L 可收起浮层。
        paused_or_eof
            || app.get_speed_menu_open()
            || app.get_popup_open()
            || app.get_magnet_open()
            || st.last_activity.elapsed() < FS_BAR_IDLE
    } else {
        true
    };
    if show != st.bar_visible || app.get_bar_visible() != show {
        st.bar_visible = show;
        app.set_bar_visible(show);
        app.window().request_redraw();
    }
    // 鼠标指针随全屏控制栏一起显隐；窗口模式或控制栏显示时始终可见
    set_cursor_visible(st.bar_visible, st);
}

/// 5) 定位 mpv 子窗口：
/// - 窗口模式：把子窗口底边收缩到控制栏/磁力面板上方（自愈 MPO 覆盖层或切文件后 mpv 重置窗口盖住底栏）；
/// - 全屏模式：子窗口高度恒为客户区满高 ch，控制栏显隐、磁力面板与弹出菜单一律用 SetWindowRgn 挖孔露出，
///   使 3 秒自动隐藏控制栏时 mpv 视频尺寸完全不变，彻底消除全屏画面缩放抖动。
/// 浮层/弹出菜单的阴影模糊半径（逻辑像素），挖孔外扩同样距离让阴影可见
const HOLE_SHADOW_MARGIN: f32 = 14.0;

/// 弹出菜单/浮动面板矩形换算为 mpv 子窗口物理像素孔位（四向外扩以露出圆角与阴影）
fn menu_hole_px(x: f32, y: f32, w: f32, h: f32, scale: f32) -> (i32, i32, i32, i32) {
    let m = (HOLE_SHADOW_MARGIN * scale).round() as i32;
    (
        (x * scale).round() as i32 - m,
        (y * scale).round() as i32 - m,
        ((x + w) * scale).round() as i32 + m,
        ((y + h) * scale).round() as i32 + m,
    )
}

/// 全屏浮动播放列表的逻辑矩形 (x, y, w, h)：贴右侧、悬于控制栏上方，Slint 与 mpv 挖孔共用
fn fs_playlist_rect(logical_w: f32, logical_h: f32) -> (f32, f32, f32, f32) {
    let w = FS_PANEL_WIDTH.min((logical_w - FS_PANEL_MARGIN * 2.0).max(180.0));
    let x = logical_w - FS_PANEL_MARGIN - w;
    let y = FS_PANEL_TOP;
    let h = (logical_h - BAR_HEIGHT - FS_PANEL_TOP - FS_PANEL_MARGIN).max(120.0);
    (x, y, w, h)
}

/// 纯计算 mpv 子窗口目标尺寸、区域挖孔与字幕基准位置，便于静默单测验证全屏不抖动
#[derive(Debug, PartialEq)]
struct ClipLayout {
    w: i32,
    h: i32,
    holes: Vec<(i32, i32, i32, i32)>,
    base_sub_pos: f32,
}

#[allow(clippy::too_many_arguments)]
fn compute_mpv_clip_layout(
    cw: i32,
    ch: i32,
    scale: f32,
    fullscreen: bool,
    bar_visible: bool,
    magnet_open: bool,
    popup: Option<(f32, f32, f32, f32)>,
    speed: Option<(f32, f32, f32, f32)>,
    fs_playlist: Option<(f32, f32, f32, f32)>,
) -> ClipLayout {
    let bar_px = (BAR_HEIGHT * scale).round() as i32;
    let magnet_px = (MAGNET_RESERVE * scale).round() as i32;
    // 全屏高度恒定不扣底部；窗口模式直接收缩子窗口高度留出控制栏/磁力面板
    let reserve_bottom_px = if fullscreen {
        0
    } else if magnet_open {
        magnet_px
    } else {
        bar_px
    };
    let h = (ch - reserve_bottom_px).max(1);

    // 全屏下从 mpv 区域挖掉底部控制栏/磁力面板，子窗口尺寸不变；窗口模式无需底部挖孔
    let mut holes: Vec<(i32, i32, i32, i32)> = Vec::new();
    if fullscreen {
        if magnet_open {
            holes.push((0, ch - magnet_px, cw, ch));
        } else if bar_visible {
            holes.push((0, ch - bar_px, cw, ch));
        }
    }
    // 全屏浮动播放列表：只挖面板自身矩形，mpv 窗口尺寸不变，不挤压视频分辨率
    if let Some((x, y, w, hh)) = fs_playlist {
        holes.push(menu_hole_px(x, y, w, hh, scale));
    }
    // 弹出菜单 / 倍速菜单只挖自身矩形的物理像素孔，周围画面保持完整可见
    if !magnet_open {
        if let Some((x, y, w, hh)) = popup {
            holes.push(menu_hole_px(x, y, w, hh, scale));
        } else if let Some((x, y, w, hh)) = speed {
            holes.push(menu_hole_px(x, y, w, hh, scale));
        }
    }

    // 字幕基准位置：窗口模式子窗口已扣底栏，96% 贴底即可；
    // 全屏按控制栏/面板裁剪后的可见高度换算，并忽略控制栏自动隐藏，避免字幕被挡或随显隐跳动。
    let base_sub_pos = if fullscreen && ch > 0 {
        let cut = if magnet_open { magnet_px } else { bar_px };
        ((ch - cut).max(1) as f32 * 100.0 / ch as f32 - 4.0).clamp(6.0, 96.0)
    } else {
        96.0
    };
    ClipLayout { w: cw, h, holes, base_sub_pos }
}

fn sync_mpv_window_geometry(app: &AppWindow, st: &mut PlayerState) {
    let scale = app.window().scale_factor().max(0.01);
    st.panel_px = if st.playlist_open && !st.fullscreen {
        (PANEL_WIDTH * scale).round() as i32
    } else {
        0
    };
    let win_size = app.window().size();
    let fs_rect = fs_playlist_rect(win_size.width as f32 / scale, win_size.height as f32 / scale);
    if (app.get_fs_playlist_x() - fs_rect.0).abs() > 0.01 {
        app.set_fs_playlist_x(fs_rect.0);
    }
    if (app.get_fs_playlist_y() - fs_rect.1).abs() > 0.01 {
        app.set_fs_playlist_y(fs_rect.1);
    }
    if (app.get_fs_playlist_w() - fs_rect.2).abs() > 0.01 {
        app.set_fs_playlist_w(fs_rect.2);
    }
    if (app.get_fs_playlist_h() - fs_rect.3).abs() > 0.01 {
        app.set_fs_playlist_h(fs_rect.3);
    }

    // 缓存的子窗口句柄可能因 mpv 重建视频窗口而失效：先校验句柄与父窗口归属
    if let Some(h) = st.mpv_hwnd {
        let valid = unsafe { win32::IsWindow(h) != 0 && win32::GetParent(h) == st.window_hwnd };
        if !valid {
            st.mpv_hwnd = None;
            st.shown = false;
            st.last_clip = ClipState::default();
        }
    }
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
            st.last_clip = ClipState::default();
        }
    }
    let Some(h) = st.mpv_hwnd else { return };

    // 注意：mpv 在加载/切换视频时可能把自己的子窗口重置成整个客户区或移动位置，
    // 所以每次都对比屏幕坐标左上角 + 宽高（不只是宽高），不一致立即摆正。
    let mut crc = win32::Rect::default();
    let mut prc = win32::Rect::default();
    let mut origin = win32::Point { x: 0, y: 0 };
    if unsafe { win32::GetWindowRect(h, &mut crc) } != 0
        && unsafe { win32::GetClientRect(st.window_hwnd, &mut prc) } != 0
        && unsafe { win32::ClientToScreen(st.window_hwnd, &mut origin) } != 0
    {
        let cw = (prc.right - prc.left - st.panel_px).max(1);
        let ch = (prc.bottom - prc.top).max(1);
        let layout = compute_mpv_clip_layout(
            cw,
            ch,
            scale,
            st.fullscreen,
            st.bar_visible,
            app.get_magnet_open(),
            if app.get_popup_open() {
                Some((
                    app.get_popup_x(),
                    app.get_popup_y(),
                    app.get_popup_width(),
                    app.get_popup_height(),
                ))
            } else {
                None
            },
            if app.get_speed_menu_open() {
                Some((
                    app.get_speed_menu_x(),
                    app.get_speed_menu_y(),
                    app.get_speed_menu_w(),
                    app.get_speed_menu_h(),
                ))
            } else {
                None
            },
            if st.fullscreen && app.get_playlist_open() {
                Some(fs_rect)
            } else {
                None
            },
        );
        let th = layout.h;

        let moved_or_resized = crc.left != origin.x
            || crc.top != origin.y
            || crc.right - crc.left != layout.w
            || crc.bottom - crc.top != th;
        if moved_or_resized {
            unsafe {
                win32::SetWindowPos(h, 0, 0, 0, layout.w, th, win32::SWP_NOZORDER | win32::SWP_NOACTIVATE);
            }
        }

        let clip = ClipState { w: layout.w, h: th, holes: layout.holes.clone() };
        // SetWindowPos 改变尺寸后旧区域仍按旧大小保留，必须连同区域一起重设；
        // 精确核验当前区域与预期一致，外部重置能在 100ms 内自愈，且无变化时不会重复 SetWindowRgn 闪烁。
        let rgn_stale = !win32::window_rgn_matches(h, layout.w, th, &layout.holes);
        if moved_or_resized || st.last_clip != clip || rgn_stale {
            win32::set_window_clip(h, layout.w, th, &layout.holes);
            st.last_clip = clip;
        }

        if (st.base_sub_pos - layout.base_sub_pos).abs() > 0.01 {
            st.base_sub_pos = layout.base_sub_pos;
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
    use super::{compute_mpv_clip_layout, fs_playlist_rect, menu_hole_px};

    #[test]
    fn hole_rect_scales_with_margin() {
        // 100,100 起 200x100，1.5x 缩放，四向外扩 14 逻辑像素 = 21 物理像素（露出阴影）
        assert_eq!(menu_hole_px(100.0, 100.0, 200.0, 100.0, 1.5), (129, 129, 471, 321));
    }

    #[test]
    fn fullscreen_bar_toggle_keeps_mpv_size_constant() {
        // 3000x2000 物理像素、150% 缩放、控制栏 84 逻辑像素 = 126 物理像素
        let shown = compute_mpv_clip_layout(3000, 2000, 1.5, true, true, false, None, None, None);
        let hidden = compute_mpv_clip_layout(3000, 2000, 1.5, true, false, false, None, None, None);
        assert_eq!(shown.h, 2000);
        assert_eq!(hidden.h, 2000);
        assert_eq!(shown.holes, vec![(0, 1874, 3000, 2000)]);
        assert!(hidden.holes.is_empty());
        // 字幕基准不随控制栏显隐跳动，且避开底栏
        assert_eq!(shown.base_sub_pos, hidden.base_sub_pos);
        assert!(shown.base_sub_pos > 85.0 && shown.base_sub_pos < 96.0);
    }

    #[test]
    fn fullscreen_popup_and_magnet_use_holes_without_resizing() {
        let base = compute_mpv_clip_layout(3000, 2000, 1.5, true, true, false, None, None, None);
        let popup = compute_mpv_clip_layout(
            3000, 2000, 1.5, true, true, false, Some((100.0, 400.0, 280.0, 300.0)), None, None,
        );
        assert_eq!(popup.h, base.h);
        assert_eq!(popup.holes.len(), 2);
        assert_eq!(popup.holes[0], (0, 1874, 3000, 2000));
        assert_eq!(popup.holes[1], (129, 579, 591, 1071));

        let magnet = compute_mpv_clip_layout(3000, 2000, 1.5, true, true, true, None, None, None);
        assert_eq!(magnet.h, 2000);
        assert_eq!(magnet.holes, vec![(0, 1694, 3000, 2000)]);
        assert!(magnet.base_sub_pos < shown_sub_pos());
    }

    fn shown_sub_pos() -> f32 {
        compute_mpv_clip_layout(3000, 2000, 1.5, true, true, false, None, None, None).base_sub_pos
    }

    #[test]
    fn fullscreen_floating_playlist_overlays_without_resizing() {
        // 2000x1333 逻辑像素（150% 缩放 = 3000x2000 物理）
        let rect = fs_playlist_rect(2000.0, 4000.0 / 3.0);
        assert_eq!(rect.0, 1716.0);
        assert_eq!(rect.1, 16.0);
        assert_eq!(rect.2, 268.0);
        assert!((rect.3 - 3652.0 / 3.0).abs() < 0.01);

        let base = compute_mpv_clip_layout(3000, 2000, 1.5, true, true, false, None, None, None);
        let with_panel = compute_mpv_clip_layout(3000, 2000, 1.5, true, true, false, None, None, Some(rect));
        assert_eq!(with_panel.w, base.w);
        assert_eq!(with_panel.h, base.h);
        assert_eq!(with_panel.holes.len(), 2);
        assert_eq!(with_panel.holes[0], (0, 1874, 3000, 2000));
        assert_eq!(with_panel.holes[1], (2553, 3, 2997, 1871));
    }

    #[test]
    fn windowed_mode_still_shrinks_child_height() {
        let normal = compute_mpv_clip_layout(1200, 800, 1.5, false, true, false, None, None, None);
        assert_eq!(normal.h, 800 - 126);
        assert!(normal.holes.is_empty());
        assert_eq!(normal.base_sub_pos, 96.0);
        let magnet = compute_mpv_clip_layout(1200, 800, 1.5, false, true, true, None, None, None);
        assert_eq!(magnet.h, 800 - 306);
        assert!(magnet.holes.is_empty());
    }
}
