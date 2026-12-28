#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adjust;
mod default_app;
mod menu;
mod mpv;
mod player;
mod single_instance;
mod settings;
mod state;
mod store;
mod tick;
mod torrent;
mod tray;
mod util;
mod win32;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::{CloseRequestResponse, ComponentHandle, ModelRc, Timer, TimerMode};
use slint::winit_030::winit::window::Fullscreen;
use slint::winit_030::WinitWindowAccessor;
slint::include_modules!();

use crate::menu::*;
use crate::player::*;
use crate::settings::*;
use crate::state::*;
use crate::store::*;
use crate::tick::*;
use crate::util::{fmt_speed, fmt_time, to_abs};

/// 绑定无参数回调：自动升级弱引用并借用 PlayerState
macro_rules! bind {
    ($app:ident, $state:ident, $reg:ident, |$a:ident, $s:ident| $body:block) => {{
        let weak = $app.as_weak();
        let st = $state.clone();
        $app.$reg(move || {
            let Some($a) = weak.upgrade() else { return };
            #[allow(unused_mut)]
            let mut $s = st.borrow_mut();
            $body
        });
    }};
}

/// 绑定单参数回调：闭包参数依次为 (回调参数, app, state)
macro_rules! bind1 {
    ($app:ident, $state:ident, $reg:ident, |$arg:ident, $a:ident, $s:ident| $body:block) => {{
        let weak = $app.as_weak();
        let st = $state.clone();
        $app.$reg(move |$arg| {
            let Some($a) = weak.upgrade() else { return };
            #[allow(unused_mut)]
            let mut $s = st.borrow_mut();
            $body
        });
    }};
}

fn main() -> Result<(), slint::PlatformError> {
    // 绿色便携存储初始化：必要时把旧 %APPDATA% 配置复制到 exe 同级 data 目录
    init_storage();

    // 支持命令行传入视频路径（可多个），例如：haiwan-player.exe a.mp4 b.mp4
    let cli_files: Vec<PathBuf> = std::env::args()
        .skip(1)
        .map(PathBuf::from)
        .map(to_abs)
        .filter(|p| p.is_file())
        .collect();

    // 单窗口模式（默认开启）：已有同便携目录的实例时，把双击文件转发过去后本进程直接退出
    if Settings::load().single_instance && single_instance::try_forward(&cli_files) {
        return Ok(());
    }

    // 后台线程预加载 libmpv-2.dll，避免 100+ MB DLL 加载阻塞主窗口首帧后的 UI
    mpv::preload_library_async();

    // 命令行没传文件时，恢复上次保存的播放列表
    let initial = if cli_files.is_empty() { load_saved_playlist() } else { cli_files };

    let app = AppWindow::new()?;
    single_instance::start_server();
    // 只设定初始窗口大小，之后由用户缩放 / 全屏自由改变
    app.window().set_size(slint::LogicalSize::new(1200.0, 720.0));
    app.set_speed_text(fmt_speed(1.0).into());
    app.set_status_text(
        "点击「打开」选择本地文件，或直接把视频拖进窗口；点「磁力」可粘贴磁力链接边下边播\n\n右键 更多菜单 · ? 快捷键 · 空格 播放暂停 · F/双击 全屏"
            .into(),
    );

    let state = Rc::new(RefCell::new(PlayerState::new(initial)));
    {
        let mut s = state.borrow_mut();
        refresh_playlist(&s);
        app.set_items(ModelRc::from(s.model.clone()));
        if let Some(i) = s.current {
            app.set_current_index(i as i32);
        }
        init_magnet_tasks(&app, &mut s);
    }

    bind!(app, state, on_open_clicked, |app, s| {
        open_files_dialog(&app, &mut s);
    });
    bind!(app, state, on_play_pause, |app, s| {
        toggle_play(&app, &mut s);
    });
    bind!(app, state, on_video_tap, |app, s| {
        // 菜单刚关闭的 300ms 内忽略，防止菜单点击穿透误暂停
        if let Some(t) = s.last_popup_closed {
            if t.elapsed() < Duration::from_millis(300) {
                return;
            }
        }
        toggle_play(&app, &mut s);
    });
    bind!(app, state, on_seek_back, |_app, s| {
        if let Some(mpv) = s.mpv.as_ref() {
            let _ = mpv.seek_relative(-10.0);
        }
    });
    bind!(app, state, on_seek_forward, |_app, s| {
        if let Some(mpv) = s.mpv.as_ref() {
            let _ = mpv.seek_relative(10.0);
        }
    });
    bind1!(app, state, on_seek_pressed, |pressed, _app, s| {
        s.seek_dragging = pressed;
    });
    bind1!(app, state, on_seek, |progress, app, s| {
        let Some(mpv) = s.mpv.as_ref() else { return };
        if let Some(dur) = mpv.duration() {
            if dur > 0.0 {
                let t = (progress as f64).clamp(0.0, 1.0) * dur;
                let _ = mpv.seek_absolute(t);
                s.seek_guard = Some((t, Instant::now()));
                app.set_progress(progress.clamp(0.0, 1.0));
                app.set_time_text(format!("{} / {}", fmt_time(t), fmt_time(dur)).into());
            }
        }
    });
    bind1!(app, state, on_volume_changed, |v, app, s| {
        app.set_volume(v);
        if let Some(mpv) = s.mpv.as_ref() {
            let _ = mpv.set_volume(v as f64);
            // 调音量即自动解除静音
            if s.muted {
                let _ = mpv.set_mute(false);
            }
        }
    });
    bind1!(app, state, on_volume_step, |delta, app, s| {
        let cur = s
            .mpv
            .as_ref()
            .and_then(|m| m.volume())
            .unwrap_or(app.get_volume() as f64);
        let next = (cur + delta as f64).clamp(0.0, 130.0);
        if let Some(mpv) = s.mpv.as_ref() {
            let _ = mpv.set_volume(next);
            if s.muted {
                let _ = mpv.set_mute(false);
            }
        }
        app.set_volume(next as f32);
    });
    bind!(app, state, on_toggle_mute, |app, s| {
        let Some(mpv) = s.mpv.as_ref() else { return };
        let next = !s.muted;
        let _ = mpv.set_mute(next);
        s.muted = next;
        app.set_muted(next);
    });
    bind1!(app, state, on_speed_selected, |v, app, s| {
        mark_activity(&app, &mut s);
        let Some(mpv) = s.mpv.as_ref() else { return };
        let _ = mpv.set_speed(v as f64);
        app.set_speed(v);
        app.set_speed_text(fmt_speed(v as f64).into());
    });
    bind!(app, state, on_user_activity, |app, s| {
        mark_activity(&app, &mut s);
    });
    bind!(app, state, on_toggle_fullscreen, |app, s| {
        let fs = !s.fullscreen;
        s.fullscreen = fs;
        // 进入/退出全屏时先显示控制栏，并重置自动隐藏计时
        s.bar_visible = true;
        s.last_activity = Instant::now();
        app.set_fullscreen(fs);
        app.set_bar_visible(true);
        let _ = app.window().with_winit_window(|w| {
            w.set_fullscreen(if fs { Some(Fullscreen::Borderless(None)) } else { None });
        });
    });
    bind!(app, state, on_toggle_playlist, |app, s| {
        s.playlist_open = !s.playlist_open;
        app.set_playlist_open(s.playlist_open);
        s.settings.playlist_open = s.playlist_open;
        s.settings.save();
    });
    bind1!(app, state, on_play_index, |i, app, s| {
        if i >= 0 {
            load_index(&app, &mut s, i as usize);
        }
    });
    bind1!(app, state, on_remove_index, |i, app, s| {
        if i >= 0 {
            remove_playlist_item(&app, &mut s, i as usize);
        }
    });
    bind!(app, state, on_clear_playlist, |app, s| {
        clear_playlist(&app, &mut s);
    });
    bind1!(app, state, on_play_magnet_index, |i, app, s| {
        if i >= 0 {
            activate_magnet_task(&app, &mut s, i as usize);
        }
    });
    bind1!(app, state, on_remove_magnet_index, |i, app, s| {
        if i >= 0 {
            remove_magnet_task_item(&app, &mut s, i as usize);
        }
    });
    bind!(app, state, on_toggle_magnet_list, |app, s| {
        s.magnet_list_open = !s.magnet_list_open;
        app.set_magnet_list_open(s.magnet_list_open);
    });

    // 通用弹出菜单
    bind1!(app, state, on_popup_pick, |i, app, s| {
        handle_menu_pick(&app, &mut s, i);
    });
    bind!(app, state, on_popup_close, |app, s| {
        close_popup(&app, &mut s);
    });
    bind!(app, state, on_popup_sub_menu, |app, s| {
        toggle_tag_menu(&app, &mut s, "sub", open_sub_menu);
    });
    bind!(app, state, on_popup_loop_menu, |app, s| {
        toggle_tag_menu(&app, &mut s, "loop", open_loop_menu);
    });
    bind!(app, state, on_popup_aspect_menu, |app, s| {
        toggle_tag_menu(&app, &mut s, "aspect", open_aspect_menu);
    });
    bind!(app, state, on_popup_help, |app, s| {
        if app.get_popup_open() && app.get_popup_tag().as_str() == "help" {
            close_popup(&app, &mut s);
        } else {
            let x = cursor_logical_x(&app, &s);
            push_current_to_nav(&app, &mut s);
            open_help_menu(&app, &mut s, x);
        }
    });
    bind!(app, state, on_popup_audio_menu, |app, s| {
        toggle_tag_menu(&app, &mut s, "audio", open_audio_menu);
    });
    bind!(app, state, on_ab_cycle, |app, s| {
        ab_cycle(&app, &mut s);
    });
    bind!(app, state, on_chapter_prev, |app, s| {
        chapter_step(&app, &mut s, -1);
    });
    bind!(app, state, on_chapter_next, |app, s| {
        chapter_step(&app, &mut s, 1);
    });
    bind!(app, state, on_cycle_loop, |app, s| {
        cycle_loop_mode(&app, &mut s);
    });
    bind!(app, state, on_popup_back, |app, s| {
        popup_back(&app, &mut s);
    });
    bind!(app, state, on_screenshot, |app, s| {
        take_screenshot(&app, &mut s);
    });

    // 磁力链接：提交解析并播放（按 hash 去重入列，侧栏常驻可见）
    bind!(app, state, on_magnet_submit, |app, s| {
        let text = app.get_magnet_text().trim().to_string();
        submit_magnet_link(&app, &mut s, &text);
    });
    bind!(app, state, on_magnet_cancel, |app, _s| {
        app.set_magnet_open(false);
        app.set_magnet_status("".into());
    });

    bind!(app, state, on_prev_item, |app, s| {
        step_playlist(&app, &mut s, false);
    });
    bind!(app, state, on_next_item, |app, s| {
        step_playlist(&app, &mut s, true);
    });

    // 关窗拦截：有活跃磁力任务时关窗进入后台驻留（隐藏窗口但保留原生 HWND/mpm/BT 会话），
    // 无磁力任务时正常关窗退出进程。
    {
        let weak = app.as_weak();
        let st_close = state.clone();
        app.window().on_close_requested(move || {
            let Some(app) = weak.upgrade() else { return CloseRequestResponse::HideWindow };
            let Ok(mut s) = st_close.try_borrow_mut() else { return CloseRequestResponse::HideWindow };
            on_close_request(&app, &mut s)
        });
    }

    // 系统托盘：仅在后台驻留时显示（左键/菜单唤醒窗口，支持暂停下载与停止退出）
    {
        let tray_icon = crate::tray::TrayIcon::new()?;
        let _ = tray_icon.hide();
        {
            let weak = app.as_weak();
            let st = state.clone();
            tray_icon.on_open_window(move || {
                let Some(app) = weak.upgrade() else { return };
                let mut s = st.borrow_mut();
                if s.bg_resident || !app.window().is_visible() {
                    wake_from_background(&app, &mut s);
                } else {
                    bring_to_front(&app, &mut s);
                }
            });
        }
        {
            let weak = app.as_weak();
            let st = state.clone();
            tray_icon.on_toggle_pause(move || {
                let Some(app) = weak.upgrade() else { return };
                let mut s = st.borrow_mut();
                let Some(t) = s.torrent.as_ref() else { return };
                if s.magnet_dl_paused {
                    t.resume_download();
                    s.magnet_dl_paused = false;
                    if let Some(task) = s.magnet_tasks.iter_mut().find(|x| x.active) {
                        task.status = crate::state::MagnetStatus::Downloading;
                    }
                } else {
                    t.pause_download();
                    s.magnet_dl_paused = true;
                    if let Some(task) = s.magnet_tasks.iter_mut().find(|x| x.active) {
                        task.status = crate::state::MagnetStatus::Paused;
                    }
                }
                refresh_magnet_tasks(&app, &mut s);
            });
        }
        {
            let weak = app.as_weak();
            let st = state.clone();
            tray_icon.on_stop_and_quit(move || {
                let Some(app) = weak.upgrade() else { return };
                {
                    let mut s = st.borrow_mut();
                    stop_magnet_task(&app, &mut s);
                }
                let _ = slint::quit_event_loop();
            });
        }
        state.borrow_mut().tray = Some(tray_icon);
    }

    // 100ms 定时器
    let timer = Timer::default();
    {
        let weak = app.as_weak();
        let st = state.clone();
        timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
            let Some(app) = weak.upgrade() else { return };
            let mut s = st.borrow_mut();
            tick(&app, &mut s);
        });
    }

    // 不调用 app.run()：它会先 app.show()。原生 winit 窗口创建时默认 visible(false)，
    // 直接启动事件循环，让 tick 在隐藏状态下完成 mpv 初始化与子窗口摆位后再一次性亮窗。
    let result = slint::run_event_loop();

    // 退出前恢复鼠标指针，保存历史、设置与磁力任务记录，并释放 mpv / BT 引擎 / 托盘图标
    save_magnet_records_from_state(&state.borrow());
    record_current_history(&mut state.borrow_mut());
    sync_settings(&mut state.borrow_mut());
    set_cursor_visible(true, &mut state.borrow_mut());
    crate::tray::hide_tray(&mut state.borrow_mut());
    let _ = state.borrow_mut().tray.take();
    let _ = state.borrow_mut().mpv.take();
    let _ = state.borrow_mut().torrent.take();
    drop(timer);
    result?;
    Ok(())
}
