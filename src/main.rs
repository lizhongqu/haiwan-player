#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adjust;
mod menu;
mod mpv;
mod player;
mod settings;
mod state;
mod store;
mod tick;
mod torrent;
mod util;
mod win32;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::{ModelRc, Timer, TimerMode};
use slint::winit_030::winit::window::Fullscreen;
use slint::winit_030::WinitWindowAccessor;
slint::include_modules!();

use crate::menu::*;
use crate::player::*;
use crate::settings::*;
use crate::state::*;
use crate::store::*;
use crate::tick::*;
use crate::torrent::TorrentEngine;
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
    let initial: Vec<PathBuf> = std::env::args()
        .skip(1)
        .map(PathBuf::from)
        .map(to_abs)
        .filter(|p| p.is_file())
        .collect();
    // 命令行没传文件时，恢复上次保存的播放列表
    let initial = if initial.is_empty() { load_saved_playlist() } else { initial };

    let app = AppWindow::new()?;
    // 只设定初始窗口大小，之后由用户缩放 / 全屏自由改变
    app.window().set_size(slint::LogicalSize::new(1024.0, 640.0));
    app.set_speed_text(fmt_speed(1.0).into());
    app.set_status_text(
        "点击「打开」选择本地文件，或直接把视频拖进窗口；点「磁力」可粘贴磁力链接边下边播\n\n右键 更多菜单 · ? 快捷键 · 空格 播放暂停 · F/双击 全屏"
            .into(),
    );

    let state = Rc::new(RefCell::new(PlayerState::new(initial)));
    {
        let s = state.borrow();
        refresh_playlist(&s);
        app.set_items(ModelRc::from(s.model.clone()));
        if let Some(i) = s.current {
            app.set_current_index(i as i32);
        }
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

    // 磁力链接：提交解析并播放
    bind!(app, state, on_magnet_submit, |app, s| {
        let text = app.get_magnet_text().trim().to_string();
        if text.is_empty() {
            app.set_magnet_status("请先粘贴磁力链接（magnet:?xt=urn:btih:...）".into());
            return;
        }
        if s.torrent.is_none() {
            s.torrent = Some(TorrentEngine::new());
        }
        // 停掉旧任务并递增请求号，旧任务的事件会全部失效
        if let Some(t) = s.torrent.as_ref() {
            t.stop();
        }
        s.streaming = false;
        s.magnet_title.clear();
        s.torrent_req = s.torrent_req.wrapping_add(1);
        let req = s.torrent_req;
        app.set_stream_status("".into());
        app.set_magnet_status("解析种子中…（最多等待 60 秒）".into());
        if let Some(t) = s.torrent.as_ref() {
            t.play(req, &text);
        }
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

    let result = app.run();

    // 退出前恢复鼠标指针，保存历史与设置，并释放 mpv / BT 引擎
    record_current_history(&mut state.borrow_mut());
    sync_settings(&mut state.borrow_mut());
    set_cursor_visible(true, &mut state.borrow_mut());
    let _ = state.borrow_mut().mpv.take();
    let _ = state.borrow_mut().torrent.take();
    drop(timer);
    result?;
    Ok(())
}
