//! 弹出菜单：MenuAction 定义、菜单构建、动作分发与循环模式切换。

use std::time::Instant;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::adjust::{
    apply_channel_mode, apply_sub_pos, channel_mode_name, current_spdif_mode, read_eq,
    spdif_prop_value, step_f64_prop,
};
use crate::default_app;
use crate::mpv::Mpv;
use crate::player::{
    add_external_subtitle, close_popup, open_files_dialog, show_notice, stop_magnet_task,
    stop_playback, take_screenshot, toggle_play,
};
use crate::settings::LoopMode;
use crate::state::{mark_activity, PlayerState, BAR_HEIGHT, PANEL_WIDTH};
use crate::store::{clean_temp_cache, cache_dir, save_history};
use crate::util::{fmt_size, fmt_time};
use crate::{win32, AppWindow};

const POPUP_NAV_MAX: usize = 16;

#[derive(Clone, Debug)]
pub enum MenuAction {
    MediaMenu,
    VideoMenu,
    BackToContext,
    HelpPick,
    AudioAdvMenu,
    ChannelMenu,
    ChannelMode(String),
    DeviceMenu,
    SetDevice(String),
    SpdifMenu,
    SetSpdif(u8),
    RotateMenu,
    SetRotate(i64),
    SetDeinterlace(bool),
    AbMenu,
    AbSetA,
    AbSetB,
    AbClear,
    ChapterMenu,
    JumpChapter(usize),
    LoopMenu,
    SetLoop(LoopMode),
    SubAdjustMenu,
    SubDelayStep(f64),
    SubDelayReset,
    SubScaleStep(f64),
    SubScaleReset,
    SubPosStep(f32),
    SubPosReset,
    AspectMenu,
    SetAspect(String),
    SyncMenu,
    AudioDelayStep(f64),
    AudioDelayReset,
    EqMenu,
    EqStep(String, f64),
    EqReset,
    AudioTrack(String),
    AudioMenu,
    SubOff,
    SubTrack(String),
    SubAdd,
    SubMenu,
    Screenshot,
    TogglePlay,
    OpenFile,
    ClearHistory,
    ToggleDefaultApp,
    ToggleSingleInstance,
    StopMagnetTask,
    CleanMagnetCache,
}

impl MenuAction {
    /// 进入下级子菜单：压入导航栈，原地替换菜单内容而不关闭重开
    fn opens_submenu(&self) -> bool {
        matches!(
            self,
            MenuAction::MediaMenu
                | MenuAction::VideoMenu
                | MenuAction::AudioAdvMenu
                | MenuAction::ChannelMenu
                | MenuAction::DeviceMenu
                | MenuAction::SpdifMenu
                | MenuAction::RotateMenu
                | MenuAction::AbMenu
                | MenuAction::ChapterMenu
                | MenuAction::LoopMenu
                | MenuAction::SubAdjustMenu
                | MenuAction::AspectMenu
                | MenuAction::SyncMenu
                | MenuAction::EqMenu
                | MenuAction::AudioMenu
                | MenuAction::SubMenu
        )
    }

    /// 点选后保持菜单打开并原地刷新勾选状态（连续微调 / 试听对比），同时保留高亮行
    fn keeps_open(&self) -> bool {
        matches!(
            self,
            MenuAction::HelpPick
                | MenuAction::ChannelMode(_)
                | MenuAction::SetDevice(_)
                | MenuAction::SetSpdif(_)
                | MenuAction::SetRotate(_)
                | MenuAction::SetDeinterlace(_)
                | MenuAction::AbSetA
                | MenuAction::AbSetB
                | MenuAction::AbClear
                | MenuAction::SubDelayStep(_)
                | MenuAction::SubDelayReset
                | MenuAction::SubScaleStep(_)
                | MenuAction::SubScaleReset
                | MenuAction::SubPosStep(_)
                | MenuAction::SubPosReset
                | MenuAction::SetAspect(_)
                | MenuAction::AudioDelayStep(_)
                | MenuAction::AudioDelayReset
        | MenuAction::EqStep(_, _)
        | MenuAction::EqReset
        | MenuAction::ToggleDefaultApp
        | MenuAction::ToggleSingleInstance
    )
    }
}

/// 通用弹出菜单：几何、快捷键徽标与动作表的唯一入口。
/// UI 直接读取 popup-x/y/width/height，mpv 挖孔也读同一组属性，避免两套公式漂移。
pub fn set_popup(
    app: &AppWindow,
    st: &mut PlayerState,
    title: &str,
    tag: &str,
    items: Vec<String>,
    actions: Vec<MenuAction>,
    x: f32,
) {
    let items: Vec<String> = items.into_iter().take(20).collect();
    let n = items.len();
    st.popup_actions = actions.into_iter().take(n).collect();
    let (labels, hints): (Vec<SharedString>, Vec<SharedString>) = items
        .iter()
        .map(|s| {
            let (label, hint) = split_hotkey(s);
            (SharedString::from(label), SharedString::from(hint))
        })
        .unzip();
    app.set_popup_items(ModelRc::new(VecModel::from(labels)));
    app.set_popup_hints(ModelRc::new(VecModel::from(hints)));

    let win = app.window().size();
    let scale = app.window().scale_factor().max(0.01);
    let win_w = (win.width as f32 / scale).max(320.0);
    let win_h = (win.height as f32 / scale).max(320.0);
    let panel_w = if st.playlist_open && !st.fullscreen { PANEL_WIDTH } else { 0.0 };
    let menu_w = 320.0f32.min((win_w - panel_w - 16.0).max(240.0));
    let max_h = (win_h - BAR_HEIGHT - 32.0).max(120.0);
    // 高度 = 标题区 38px + n 行步距 34px，贴合内容避免底部多余留白
    let menu_h = (38.0 + n as f32 * 34.0).min(max_h);
    let menu_y = (win_h - BAR_HEIGHT - 16.0 - menu_h).max(8.0);
    let max_x = (win_w - panel_w - menu_w - 8.0).max(8.0);
    let menu_x = x.clamp(8.0, max_x);

    app.set_popup_title(title.into());
    app.set_popup_tag(tag.into());
    app.set_popup_x(menu_x);
    app.set_popup_y(menu_y);
    app.set_popup_width(menu_w);
    app.set_popup_height(menu_h);
    app.set_popup_reserve(win_h - menu_y);
    app.set_popup_index(0);
    app.set_speed_menu_open(false);
    app.set_magnet_open(false);
    app.set_popup_open(true);
}

fn push_nav_tag(stack: &mut Vec<String>, tag: &str) {
    if tag.is_empty() || stack.last().map(String::as_str) == Some(tag) {
        return;
    }
    if stack.len() >= POPUP_NAV_MAX {
        stack.remove(0);
    }
    stack.push(tag.to_string());
}

/// 把当前打开的菜单压入导航历史（供从菜单内进入子菜单或帮助页时使用）
pub fn push_current_to_nav(app: &AppWindow, st: &mut PlayerState) {
    if app.get_popup_open() {
        let tag = app.get_popup_tag().to_string();
        push_nav_tag(&mut st.popup_nav, &tag);
    }
}

fn menu_opener_for_tag(tag: &str) -> Option<fn(&AppWindow, &mut PlayerState, f32)> {
    Some(match tag {
        "ctx" => open_context_menu,
        "media" => open_media_menu,
        "video" => open_video_menu,
        "help" => open_help_menu,
        "sub" => open_sub_menu,
        "audio" => open_audio_menu,
        "audadv" => open_audio_adv_menu,
        "chmode" => open_channel_menu,
        "aodev" => open_device_menu,
        "spdif" => open_spdif_menu,
        "loop" => open_loop_menu,
        "ab" => open_ab_menu,
        "chapter" => open_chapter_menu,
        "subadj" => open_sub_adjust_menu,
        "aspect" => open_aspect_menu,
        "sync" => open_sync_menu,
        "eq" => open_eq_menu,
        "rotate" => open_rotate_menu,
        _ => return None,
    })
}

/// Esc / 返回：按导航栈逐级退回上一级菜单；栈空时关闭菜单
pub fn popup_back(app: &AppWindow, st: &mut PlayerState) {
    let x = app.get_popup_x();
    while let Some(tag) = st.popup_nav.pop() {
        if let Some(open) = menu_opener_for_tag(&tag) {
            open(app, st, x);
            return;
        }
    }
    close_popup(app, st);
}

/// 工具栏菜单按钮统一开关逻辑：同标签菜单已打开则关闭，否则清空旧栈后在鼠标位置展开
pub fn toggle_tag_menu(
    app: &AppWindow,
    st: &mut PlayerState,
    tag: &str,
    open: fn(&AppWindow, &mut PlayerState, f32),
) {
    if app.get_popup_open() && app.get_popup_tag().as_str() == tag {
        close_popup(app, st);
    } else {
        let x = cursor_logical_x(app, st);
        close_popup(app, st);
        open(app, st, x);
    }
}

pub fn set_loop_mode(app: &AppWindow, st: &mut PlayerState, mode: LoopMode) {
    st.settings.loop_mode = mode;
    st.settings.save();
    show_notice(app, st, &format!("循环模式：{}", mode.name()));
}

pub fn cycle_loop_mode(app: &AppWindow, st: &mut PlayerState) {
    let next = st.settings.loop_mode.next();
    set_loop_mode(app, st, next);
}

/// 处理通用弹出菜单点选：导航类原地切换并压栈，调整类原地刷新并保留高亮，叶子动作关闭后执行
pub fn handle_menu_pick(app: &AppWindow, st: &mut PlayerState, index: i32) {
    if index < 0 {
        return;
    }
    let Some(action) = st.popup_actions.get(index as usize).cloned() else { return };
    let px = app.get_popup_x();
    let prev_index = app.get_popup_index().max(0) as usize;
    mark_activity(app, st);

    if matches!(action, MenuAction::BackToContext) {
        popup_back(app, st);
        return;
    }
    if action.opens_submenu() {
        push_current_to_nav(app, st);
        handle_menu_action(action, app, st, px);
        return;
    }
    if action.keeps_open() {
        handle_menu_action(action, app, st, px);
        let n = st.popup_actions.len();
        let next_idx = if n == 0 { 0 } else { prev_index.min(n - 1) };
        app.set_popup_index(next_idx as i32);
        return;
    }

    close_popup(app, st);
    handle_menu_action(action, app, st, px);
}

fn handle_menu_action(action: MenuAction, app: &AppWindow, st: &mut PlayerState, px: f32) {
    match action {
        MenuAction::MediaMenu => open_media_menu(app, st, px),
        MenuAction::VideoMenu => open_video_menu(app, st, px),
        MenuAction::BackToContext => popup_back(app, st),
        MenuAction::HelpPick => {} // 帮助行只作说明展示，点击不误关帮助面板
        MenuAction::AudioAdvMenu => open_audio_adv_menu(app, st, px),
        MenuAction::ChannelMenu => open_channel_menu(app, st, px),
        MenuAction::ChannelMode(m) => {
            apply_channel_mode(st, &m);
            st.settings.save();
            open_channel_menu(app, st, px);
        }
        MenuAction::DeviceMenu => open_device_menu(app, st, px),
        MenuAction::SetDevice(name) => {
            if let Some(mpv) = st.mpv.as_ref() {
                let _ = mpv.set_prop_str("audio-device", &name);
            }
            st.settings.audio_device = name;
            st.settings.save();
            show_notice(app, st, "已切换音频输出设备");
            open_device_menu(app, st, px);
        }
        MenuAction::SpdifMenu => open_spdif_menu(app, st, px),
        MenuAction::SetSpdif(m) => {
            let prop = spdif_prop_value(m);
            if let Some(mpv) = st.mpv.as_ref() {
                let _ = mpv.set_prop_str("audio-spdif", prop);
            }
            st.settings.audio_spdif = prop.to_string();
            st.settings.save();
            if m == 0 {
                show_notice(app, st, "已关闭音频直通");
            } else {
                show_notice(app, st, "已开启直通（需外接功放/回音壁，否则可能无声）");
            }
            open_spdif_menu(app, st, px);
        }
        MenuAction::RotateMenu => open_rotate_menu(app, st, px),
        MenuAction::SetRotate(deg) => {
            if let Some(mpv) = st.mpv.as_ref() {
                let _ = mpv.set_prop_str("video-rotate", &deg.to_string());
            }
            st.settings.video_rotate = deg.rem_euclid(360);
            st.settings.save();
            open_rotate_menu(app, st, px);
        }
        MenuAction::SetDeinterlace(on) => {
            if let Some(mpv) = st.mpv.as_ref() {
                let _ = mpv.set_prop_str("deinterlace", if on { "yes" } else { "no" });
            }
            st.settings.deinterlace = on;
            st.settings.save();
            show_notice(app, st, if on { "已开启去隔行" } else { "已关闭去隔行" });
            open_rotate_menu(app, st, px);
        }
        MenuAction::AbMenu => open_ab_menu(app, st, px),
        MenuAction::AbSetA => {
            ab_set_a(app, st);
            open_ab_menu(app, st, px);
        }
        MenuAction::AbSetB => {
            ab_set_b(app, st);
            open_ab_menu(app, st, px);
        }
        MenuAction::AbClear => {
            ab_clear(app, st);
            open_ab_menu(app, st, px);
        }
        MenuAction::ChapterMenu => open_chapter_menu(app, st, px),
        MenuAction::JumpChapter(i) => jump_to_chapter(app, st, i),
        MenuAction::LoopMenu => open_loop_menu(app, st, px),
        MenuAction::SetLoop(m) => set_loop_mode(app, st, m),
        MenuAction::SubAdjustMenu => open_sub_adjust_menu(app, st, px),
        MenuAction::SubDelayStep(d) => {
            if let Some(mpv) = st.mpv.as_ref() {
                st.settings.sub_delay = step_f64_prop(mpv, "sub-delay", d, st.settings.sub_delay, -600.0, 600.0, 3);
            } else {
                st.settings.sub_delay = (st.settings.sub_delay + d).clamp(-600.0, 600.0);
            }
            st.settings.save();
            open_sub_adjust_menu(app, st, px);
        }
        MenuAction::SubDelayReset => {
            if let Some(mpv) = st.mpv.as_ref() {
                let _ = mpv.set_prop_str("sub-delay", "0");
            }
            st.settings.sub_delay = 0.0;
            st.settings.save();
            open_sub_adjust_menu(app, st, px);
        }
        MenuAction::SubScaleStep(d) => {
            if let Some(mpv) = st.mpv.as_ref() {
                st.settings.sub_scale = step_f64_prop(mpv, "sub-scale", d, st.settings.sub_scale, 0.5, 2.5, 2);
            } else {
                st.settings.sub_scale = (st.settings.sub_scale + d).clamp(0.5, 2.5);
            }
            st.settings.save();
            open_sub_adjust_menu(app, st, px);
        }
        MenuAction::SubScaleReset => {
            if let Some(mpv) = st.mpv.as_ref() {
                let _ = mpv.set_prop_str("sub-scale", "1.0");
            }
            st.settings.sub_scale = 1.0;
            st.settings.save();
            open_sub_adjust_menu(app, st, px);
        }
        MenuAction::SubPosStep(d) => {
            st.settings.sub_pos_offset = (st.settings.sub_pos_offset + d).clamp(-60.0, 20.0);
            apply_sub_pos(st);
            st.settings.save();
            open_sub_adjust_menu(app, st, px);
        }
        MenuAction::SubPosReset => {
            st.settings.sub_pos_offset = 0.0;
            apply_sub_pos(st);
            st.settings.save();
            open_sub_adjust_menu(app, st, px);
        }
        MenuAction::AspectMenu => open_aspect_menu(app, st, px),
        MenuAction::SetAspect(v) => {
            if let Some(mpv) = st.mpv.as_ref() {
                let _ = mpv.set_prop_str("video-aspect-override", &v);
            }
            st.settings.aspect = v;
            st.settings.save();
            open_aspect_menu(app, st, px);
        }
        MenuAction::SyncMenu => open_sync_menu(app, st, px),
        MenuAction::AudioDelayStep(d) => {
            if let Some(mpv) = st.mpv.as_ref() {
                st.settings.audio_delay = step_f64_prop(mpv, "audio-delay", d, st.settings.audio_delay, -10.0, 10.0, 3);
            } else {
                st.settings.audio_delay = (st.settings.audio_delay + d).clamp(-10.0, 10.0);
            }
            st.settings.save();
            open_sync_menu(app, st, px);
        }
        MenuAction::AudioDelayReset => {
            if let Some(mpv) = st.mpv.as_ref() {
                let _ = mpv.set_prop_str("audio-delay", "0");
            }
            st.settings.audio_delay = 0.0;
            st.settings.save();
            open_sync_menu(app, st, px);
        }
        MenuAction::EqMenu => open_eq_menu(app, st, px),
        MenuAction::EqStep(prop, d) => {
            if let Some(mpv) = st.mpv.as_ref() {
                let cur = read_eq(mpv, &prop) as f64;
                let next = (cur + d).clamp(-100.0, 100.0);
                let _ = mpv.set_prop_str(&prop, &format!("{next:.0}"));
                apply_eq_setting(st, &prop, next as i64);
            } else {
                let cur = match prop.as_str() {
                    "brightness" => st.settings.brightness,
                    "contrast" => st.settings.contrast,
                    _ => st.settings.saturation,
                };
                apply_eq_setting(st, &prop, cur + d as i64);
            }
            st.settings.save();
            open_eq_menu(app, st, px);
        }
        MenuAction::EqReset => {
            if let Some(mpv) = st.mpv.as_ref() {
                for k in ["brightness", "contrast", "saturation"] {
                    let _ = mpv.set_prop_str(k, "0");
                }
            }
            st.settings.brightness = 0;
            st.settings.contrast = 0;
            st.settings.saturation = 0;
            st.settings.save();
            open_eq_menu(app, st, px);
        }
        MenuAction::AudioTrack(id) => {
            if let Some(mpv) = st.mpv.as_ref() {
                let _ = mpv.set_prop_str("aid", &id);
            }
        }
        MenuAction::AudioMenu => open_audio_menu(app, st, px),
        MenuAction::SubOff => {
            if let Some(mpv) = st.mpv.as_ref() {
                let _ = mpv.set_prop_str("sid", "no");
            }
        }
        MenuAction::SubTrack(id) => {
            if let Some(mpv) = st.mpv.as_ref() {
                let _ = mpv.set_prop_str("sid", &id);
            }
        }
        MenuAction::SubAdd => add_external_subtitle(app, st),
        MenuAction::SubMenu => open_sub_menu(app, st, px),
        MenuAction::Screenshot => take_screenshot(app, st),
        MenuAction::TogglePlay => toggle_play(app, st),
        MenuAction::OpenFile => open_files_dialog(app, st),
        MenuAction::ClearHistory => {
            st.history.clear();
            save_history(&st.history);
            show_notice(app, st, "已清除播放历史");
        }
        MenuAction::ToggleDefaultApp => {
            toggle_default_app(app, st);
            open_context_menu(app, st, px);
        }
        MenuAction::ToggleSingleInstance => {
            st.settings.single_instance = !st.settings.single_instance;
            st.settings.save();
            show_notice(
                app,
                st,
                if st.settings.single_instance {
                    "已开启单窗口模式：双击视频将在本窗口插入播放"
                } else {
                    "已关闭单窗口模式：双击视频将打开新窗口"
                },
            );
            open_context_menu(app, st, px);
        }
        MenuAction::StopMagnetTask => {
            let was_streaming = st.streaming;
            if st.magnet_downloading || was_streaming || st.torrent.is_some() {
                stop_magnet_task(app, st);
                if was_streaming {
                    stop_playback(app, st);
                }
                show_notice(app, st, "已停止后台磁力下载（缓存保留，可在侧栏「磁力任务」中继续）");
            } else {
                show_notice(app, st, "当前没有磁力任务");
            }
        }
        MenuAction::CleanMagnetCache => {
            // 只清 cache/ 中未完成任务留下的临时数据；已下完的视频都在 downloads/，绝不被清掉
            let skip: Vec<String> = st
                .magnet_tasks
                .iter()
                .filter(|t| t.active || t.status == crate::state::MagnetStatus::Paused)
                .flat_map(|t| [Some(t.hash.clone()), t.cache_dir.clone()])
                .flatten()
                .filter(|h| !h.is_empty())
                .collect();
            let (n, bytes) = clean_temp_cache(&cache_dir(), &skip);
            show_notice(
                app,
                st,
                &format!("已清理临时下载缓存：{n} 项，释放 {}（已缓存视频不受影响）", fmt_size(bytes)),
            );
        }
    }
}

/// 从菜单项文本尾部拆出快捷键徽标，如 "截图  (S)" -> ("截图", "S")
fn split_hotkey(s: &str) -> (String, String) {
    if let Some(pos) = s.rfind("  (") {
        let tail = &s[pos + 3..];
        if tail.ends_with(')') && tail.len() <= 12 && !tail.contains('(') {
            return (s[..pos].to_string(), tail[..tail.len() - 1].to_string());
        }
    }
    (s.to_string(), String::new())
}

fn apply_eq_setting(st: &mut PlayerState, prop: &str, v: i64) {
    match prop {
        "brightness" => st.settings.brightness = v.clamp(-100, 100),
        "contrast" => st.settings.contrast = v.clamp(-100, 100),
        "saturation" => st.settings.saturation = v.clamp(-100, 100),
        _ => {}
    }
}

/// 快捷键说明行：统一 "说明  (快捷键)" 格式，供右侧徽标列展示
pub const HELP_ITEMS: [&str; 14] = [
    "播放 / 暂停  (空格)",
    "后退 / 前进 10 秒  (←/→)",
    "音量 +5 / -5  (↑/↓)",
    "静音 / 取消静音  (M)",
    "切换全屏（双击画面同效）  (F)",
    "打开视频文件（也可拖入）  (O)",
    "播放列表侧栏  (L)",
    "音轨选择  (B)",
    "字幕轨与字幕调整  (C)",
    "画面比例  (A)",
    "循环模式切换  (R)",
    "AB 循环：设A/设B/清除  (N)",
    "上一章 / 下一章  (,/.)",
    "截图  (S)",
];

pub fn open_help_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let labels: Vec<String> = HELP_ITEMS.iter().map(|s| s.to_string()).collect();
    let actions = vec![MenuAction::HelpPick; labels.len()];
    set_popup(app, st, "快捷键（Esc 返回/关闭 · 点外部关闭）", "help", labels, actions, x);
}

/// 当前鼠标在客户区里的逻辑 x 坐标（用于字幕菜单水平定位）
pub fn cursor_logical_x(app: &AppWindow, st: &PlayerState) -> f32 {
    let scale = app.window().scale_factor().max(0.01);
    if st.window_hwnd != 0 {
        if let Some((x, _)) = win32::client_cursor_pos(st.window_hwnd) {
            return (x as f32 / scale).max(0.0);
        }
    }
    20.0
}

pub fn open_sub_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let mut labels: Vec<String> = Vec::new();
    let mut actions: Vec<MenuAction> = Vec::new();
    if let Some(mpv) = st.mpv.as_ref() {
        let sid = mpv.prop_str("sid").unwrap_or_else(|| "no".into());
        let off = sid == "no" || sid == "off";
        labels.push(format!("{}关闭字幕", if off { "√ " } else { "    " }));
        actions.push(MenuAction::SubOff);
        let count = mpv.prop_i64("track-list/count").unwrap_or(0);
        for i in 0..count.min(64) {
            if mpv.prop_str(&format!("track-list/{i}/type")).unwrap_or_default() != "sub" {
                continue;
            }
            let id = mpv
                .prop_str(&format!("track-list/{i}/id"))
                .unwrap_or_else(|| (i + 1).to_string());
            let title = mpv.prop_str(&format!("track-list/{i}/title")).unwrap_or_default();
            let lang = mpv.prop_str(&format!("track-list/{i}/lang")).unwrap_or_default();
            let desc = if !title.trim().is_empty() {
                title.trim().to_string()
            } else if !lang.trim().is_empty() {
                format!("字幕轨 {id} ({lang})")
            } else {
                format!("字幕轨 {id}")
            };
            let selected = mpv
                .prop_bool(&format!("track-list/{i}/selected"))
                .unwrap_or(sid == id);
            let mark = if selected { "√ " } else { "    " };
            labels.push(format!("{mark}{desc}"));
            actions.push(MenuAction::SubTrack(id));
        }
    }
    if labels.is_empty() {
        labels.push("√ 关闭字幕".into());
        actions.push(MenuAction::SubOff);
    }
    let sub_count = labels.len() - 1;
    labels.push("加载外挂字幕…".into());
    actions.push(MenuAction::SubAdd);
    labels.push("字幕调整（延迟/大小/位置）…".into());
    actions.push(MenuAction::SubAdjustMenu);
    set_popup(
        app,
        st,
        &format!("字幕（共 {sub_count} 条）"),
        "sub",
        labels,
        actions,
        x,
    );
}

pub fn open_channel_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let modes = [
        ("auto", "自动（保持源声道数）"),
        ("stereo", "立体声（2.0）"),
        ("mono", "单声道（左右混音）"),
        ("left", "仅左声道"),
        ("right", "仅右声道"),
    ];
    let mut labels = Vec::new();
    let mut actions = Vec::new();
    for (m, text) in modes {
        let mark = if st.settings.channel_mode == m { "√ " } else { "    " };
        labels.push(format!("{mark}{text}"));
        actions.push(MenuAction::ChannelMode(m.to_string()));
    }
    set_popup(app, st, "声道模式", "chmode", labels, actions, x);
}

pub fn open_device_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let mut labels = Vec::new();
    let mut actions = Vec::new();
    if let Some(mpv) = st.mpv.as_ref() {
        let cur = mpv.prop_str("audio-device").unwrap_or_else(|| "auto".into());
        let cur_auto = cur == "auto" || cur.is_empty() || cur == "auto-safe";
        let count = mpv.prop_i64("audio-device-list/count").unwrap_or(0);
        for i in 0..count.min(14) {
            let name = mpv.prop_str(&format!("audio-device-list/{i}/name")).unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let desc = mpv
                .prop_str(&format!("audio-device-list/{i}/description"))
                .unwrap_or_default();
            let text = if name == "auto" {
                "自动选择（系统默认）".to_string()
            } else if !desc.trim().is_empty() {
                desc.trim().to_string()
            } else {
                name.clone()
            };
            let on = (name == "auto" && cur_auto) || cur == name;
            let mark = if on { "√ " } else { "    " };
            labels.push(format!("{mark}{text}"));
            actions.push(MenuAction::SetDevice(name));
        }
    }
    if labels.is_empty() {
        show_notice(app, st, "未获取到可用的音频输出设备");
        return;
    }
    set_popup(app, st, "音频输出设备", "aodev", labels, actions, x);
}

pub fn open_spdif_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let cur = st.mpv.as_ref().map(current_spdif_mode).unwrap_or(0);
    let opts = [
        (0u8, "关闭直通（普通音箱/耳机）"),
        (1u8, "S/PDIF 光纤直通（AC3/DTS）"),
        (2u8, "HDMI 源码直通（DTS-HD/TrueHD）"),
    ];
    let mut labels = Vec::new();
    let mut actions = Vec::new();
    for (m, text) in opts {
        let mark = if cur == m { "√ " } else { "    " };
        labels.push(format!("{mark}{text}"));
        actions.push(MenuAction::SetSpdif(m));
    }
    set_popup(app, st, "音频直通（源码输出）", "spdif", labels, actions, x);
}

pub fn open_audio_adv_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let (ad, sp) = if let Some(mpv) = st.mpv.as_ref() {
        let ad = mpv.prop_f64("audio-delay").unwrap_or(0.0);
        let sp = match current_spdif_mode(mpv) {
            1 => "S/PDIF",
            2 => "HDMI",
            _ => "关闭",
        };
        (ad, sp)
    } else {
        (0.0, "关闭")
    };
    let labels = vec![
        format!("声道模式：{}", channel_mode_name(&st.settings.channel_mode)),
        format!("音画同步：当前 {ad:+.2}s"),
        "音频输出设备…".to_string(),
        format!("音频直通：{sp}"),
    ];
    let actions = vec![
        MenuAction::ChannelMenu,
        MenuAction::SyncMenu,
        MenuAction::DeviceMenu,
        MenuAction::SpdifMenu,
    ];
    set_popup(app, st, "音频设置", "audadv", labels, actions, x);
}

pub fn open_rotate_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let (rot, deint) = if let Some(mpv) = st.mpv.as_ref() {
        let r = mpv.prop_i64("video-rotate").unwrap_or(0);
        let d = mpv.prop_bool("deinterlace").unwrap_or(false);
        (r, d)
    } else {
        (0, false)
    };
    let items = [
        (0i64, "原始方向（0°）"),
        (90i64, "顺时针旋转 90°"),
        (180i64, "旋转 180°"),
        (270i64, "逆时针旋转 90°（270°）"),
    ];
    let mut labels = Vec::new();
    let mut actions = Vec::new();
    for (ang, text) in items {
        let mark = if rot.rem_euclid(360) == ang { "√ " } else { "    " };
        labels.push(format!("{mark}{text}"));
        actions.push(MenuAction::SetRotate(ang));
    }
    labels.push(format!("{}开启去隔行", if deint { "√ " } else { "    " }));
    actions.push(MenuAction::SetDeinterlace(true));
    labels.push(format!("{}关闭去隔行", if !deint { "√ " } else { "    " }));
    actions.push(MenuAction::SetDeinterlace(false));
    set_popup(app, st, "画面旋转与去隔行", "rotate", labels, actions, x);
}

pub fn read_ab_loop(mpv: &Mpv) -> (Option<f64>, Option<f64>) {
    let one = |name: &str| -> Option<f64> {
        let s = mpv.prop_str(name)?;
        let t = s.trim();
        if t.is_empty() || t.eq_ignore_ascii_case("no") {
            return None;
        }
        t.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)
    };
    (one("ab-loop-a"), one("ab-loop-b"))
}

pub fn ab_time_text(v: Option<f64>) -> String {
    v.map(fmt_time).unwrap_or_else(|| "--:--".to_string())
}

pub fn sync_ab_markers(app: &AppWindow, st: &PlayerState) {
    let (fa, fb) = if let Some(mpv) = st.mpv.as_ref() {
        let (a, b) = read_ab_loop(mpv);
        let dur = mpv.duration().unwrap_or(0.0);
        if dur > 0.0 {
            (
                a.map(|v| (v / dur) as f32).unwrap_or(-1.0),
                b.map(|v| (v / dur) as f32).unwrap_or(-1.0),
            )
        } else {
            (-1.0, -1.0)
        }
    } else {
        (-1.0, -1.0)
    };
    if (app.get_ab_a_pos() - fa).abs() > 0.0005 {
        app.set_ab_a_pos(fa);
    }
    if (app.get_ab_b_pos() - fb).abs() > 0.0005 {
        app.set_ab_b_pos(fb);
    }
}

pub fn ab_set_a(app: &AppWindow, st: &mut PlayerState) {
    let Some(mpv) = st.mpv.as_ref() else {
        show_notice(app, st, "请先播放视频再设置 AB 循环");
        return;
    };
    if !st.has_video {
        show_notice(app, st, "请先播放视频再设置 AB 循环");
        return;
    }
    let pos = mpv.time_pos().unwrap_or(0.0).max(0.0);
    let (_, b) = read_ab_loop(mpv);
    let _ = mpv.set_prop_str("ab-loop-a", &format!("{pos:.3}"));
    if let Some(bv) = b {
        if bv <= pos + 0.2 {
            let _ = mpv.set_prop_str("ab-loop-b", "no");
        }
    }
    sync_ab_markers(app, st);
    let msg = format!("已设 A 点：{}（设 B 点后开始循环）", fmt_time(pos));
    show_notice(app, st, &msg);
}

pub fn ab_set_b(app: &AppWindow, st: &mut PlayerState) {
    let Some(mpv) = st.mpv.as_ref() else {
        show_notice(app, st, "请先播放视频再设置 AB 循环");
        return;
    };
    if !st.has_video {
        show_notice(app, st, "请先播放视频再设置 AB 循环");
        return;
    }
    let pos = mpv.time_pos().unwrap_or(0.0).max(0.0);
    let (a, _) = read_ab_loop(mpv);
    if let Some(av) = a {
        // B 早于 A 时自动交换，保证 A < B 区间有效
        if pos <= av + 0.2 {
            let _ = mpv.set_prop_str("ab-loop-a", &format!("{pos:.3}"));
            let _ = mpv.set_prop_str("ab-loop-b", &format!("{av:.3}"));
        } else {
            let _ = mpv.set_prop_str("ab-loop-b", &format!("{pos:.3}"));
        }
        let (na, nb) = read_ab_loop(mpv);
        sync_ab_markers(app, st);
        let msg = format!("AB 循环已开启：{} ~ {}", ab_time_text(na), ab_time_text(nb));
        show_notice(app, st, &msg);
    } else {
        let _ = mpv.set_prop_str("ab-loop-b", &format!("{pos:.3}"));
        sync_ab_markers(app, st);
        show_notice(app, st, "已先设 B 点，请再设 A 点（或按 N 继续）");
    }
}

pub fn ab_clear(app: &AppWindow, st: &mut PlayerState) {
    if let Some(mpv) = st.mpv.as_ref() {
        let _ = mpv.set_prop_str("ab-loop-a", "no");
        let _ = mpv.set_prop_str("ab-loop-b", "no");
    }
    sync_ab_markers(app, st);
    show_notice(app, st, "已清除 AB 循环");
}

pub fn ab_cycle(app: &AppWindow, st: &mut PlayerState) {
    let Some(mpv) = st.mpv.as_ref() else { return };
    if !st.has_video {
        return;
    }
    match read_ab_loop(mpv) {
        (None, _) => ab_set_a(app, st),
        (Some(_), None) => ab_set_b(app, st),
        (Some(_), Some(_)) => ab_clear(app, st),
    }
}

pub fn open_ab_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let (a, b) = if let Some(mpv) = st.mpv.as_ref() {
        read_ab_loop(mpv)
    } else {
        (None, None)
    };
    let labels = vec![
        "设为 A 点（当前播放位置）".to_string(),
        "设为 B 点（当前播放位置）".to_string(),
        "清除 AB 循环".to_string(),
    ];
    let actions = vec![MenuAction::AbSetA, MenuAction::AbSetB, MenuAction::AbClear];
    set_popup(
        app,
        st,
        &format!("AB 循环（A {} · B {}）", ab_time_text(a), ab_time_text(b)),
        "ab",
        labels,
        actions,
        x,
    );
}

pub fn chapter_count(mpv: &Mpv) -> usize {
    mpv.prop_str("chapter-list/count")
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0)
}

pub fn chapter_time_title(mpv: &Mpv, i: usize) -> (f64, String) {
    let t = mpv.prop_f64(&format!("chapter-list/{i}/time")).unwrap_or(0.0);
    let title = mpv.prop_str(&format!("chapter-list/{i}/title")).unwrap_or_default();
    (t, title.trim().to_string())
}

pub fn current_chapter_idx(mpv: &Mpv, count: usize) -> usize {
    if let Some(c) = mpv.prop_str("chapter").and_then(|s| s.trim().parse::<usize>().ok()) {
        if c < count {
            return c;
        }
    }
    let pos = mpv.time_pos().unwrap_or(0.0);
    chapter_idx_at_time(pos, &chapter_times(mpv, count))
}

fn chapter_times(mpv: &Mpv, count: usize) -> Vec<f64> {
    (0..count).map(|i| chapter_time_title(mpv, i).0).collect()
}

/// 按章节起始时间推算当前章节（与原线性扫描逻辑一致）
fn chapter_idx_at_time(pos: f64, times: &[f64]) -> usize {
    let mut cur = 0usize;
    for (i, &t) in times.iter().enumerate() {
        if t <= pos + 0.05 {
            cur = i;
        } else {
            break;
        }
    }
    cur
}

/// 章节菜单窗口：最多显示 max_show 章，以当前章为中心夹取在列表范围内
fn chapter_window_range(count: usize, cur: usize, max_show: usize) -> (usize, usize) {
    let start = if count <= max_show {
        0
    } else {
        cur.saturating_sub(max_show / 2).min(count - max_show)
    };
    (start, (start + max_show).min(count))
}

pub fn jump_to_chapter(app: &AppWindow, st: &mut PlayerState, idx: usize) {
    let Some(mpv) = st.mpv.as_ref() else { return };
    let count = chapter_count(mpv);
    if count == 0 {
        show_notice(app, st, "当前视频没有章节");
        return;
    }
    let i = idx.min(count - 1);
    let (t, title) = chapter_time_title(mpv, i);
    let ts = format!("{:.3}", t.max(0.0));
    let _ = mpv.cmd(&["seek", &ts, "absolute+exact"]);
    if mpv.eof_reached() {
        let _ = mpv.set_pause(false);
        st.last_eof = false;
        app.set_is_playing(true);
    }
    st.seek_guard = Some((t, Instant::now()));
    let short_title: String = title.chars().take(22).collect();
    let msg = if short_title.is_empty() {
        format!("第 {} / {} 章", i + 1, count)
    } else {
        format!("第 {} / {} 章 · {short_title}", i + 1, count)
    };
    show_notice(app, st, &msg);
}

pub fn chapter_step(app: &AppWindow, st: &mut PlayerState, delta: i32) {
    let Some(mpv) = st.mpv.as_ref() else { return };
    let count = chapter_count(mpv);
    if count == 0 {
        show_notice(app, st, "当前视频没有章节");
        return;
    }
    let cur = current_chapter_idx(mpv, count) as i32;
    let next = (cur + delta).clamp(0, count as i32 - 1) as usize;
    jump_to_chapter(app, st, next);
}

pub fn open_chapter_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let Some(mpv) = st.mpv.as_ref() else { return };
    let count = chapter_count(mpv);
    if count == 0 {
        show_notice(app, st, "当前视频没有章节");
        return;
    }
    let cur = current_chapter_idx(mpv, count);
    let (start, end) = chapter_window_range(count, cur, 12);
    let mut labels = Vec::new();
    let mut actions = Vec::new();
    for i in start..end {
        let (t, title) = chapter_time_title(mpv, i);
        let short_title: String = title.chars().take(14).collect();
        let suffix = if short_title.is_empty() { String::new() } else { format!(" {short_title}") };
        let mark = if i == cur { "√ " } else { "    " };
        labels.push(format!("{mark}{}. {}{}", i + 1, fmt_time(t), suffix));
        actions.push(MenuAction::JumpChapter(i));
    }
    set_popup(
        app,
        st,
        &format!("章节（第 {} / 共 {count} 章）", cur + 1),
        "chapter",
        labels,
        actions,
        x,
    );
}

pub fn open_loop_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let items = [
        (LoopMode::List, "列表循环（播完列表回到第 1 首）"),
        (LoopMode::Single, "单曲循环"),
        (LoopMode::Sequential, "顺序播放（播完列表停止）"),
    ];
    let mut labels = Vec::new();
    let mut actions = Vec::new();
    for (m, text) in items {
        let mark = if st.settings.loop_mode == m { "√ " } else { "    " };
        labels.push(format!("{mark}{text}"));
        actions.push(MenuAction::SetLoop(m));
    }
    set_popup(
        app,
        st,
        &format!("循环模式：{}", st.settings.loop_mode.name()),
        "loop",
        labels,
        actions,
        x,
    );
}

pub fn open_sub_adjust_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let (delay, scale) = if let Some(mpv) = st.mpv.as_ref() {
        let d = mpv.prop_f64("sub-delay").unwrap_or(0.0);
        let sc = mpv.prop_f64("sub-scale").unwrap_or(1.0);
        (d, sc)
    } else {
        (0.0, 1.0)
    };
    let pct = (scale * 100.0).round() as i64;
    let labels = vec![
        "字幕提前 0.1s".to_string(),
        "字幕延后 0.1s".to_string(),
        "字幕提前 0.5s".to_string(),
        "字幕延后 0.5s".to_string(),
        "字幕缩小（比例 -10%）".to_string(),
        "字幕放大（比例 +10%）".to_string(),
        "字幕位置上移".to_string(),
        "字幕位置下移".to_string(),
        "重置字幕延迟".to_string(),
        "重置字幕大小".to_string(),
        "重置字幕位置".to_string(),
    ];
    let actions = vec![
        MenuAction::SubDelayStep(-0.1),
        MenuAction::SubDelayStep(0.1),
        MenuAction::SubDelayStep(-0.5),
        MenuAction::SubDelayStep(0.5),
        MenuAction::SubScaleStep(-0.1),
        MenuAction::SubScaleStep(0.1),
        MenuAction::SubPosStep(-4.0),
        MenuAction::SubPosStep(4.0),
        MenuAction::SubDelayReset,
        MenuAction::SubScaleReset,
        MenuAction::SubPosReset,
    ];
    set_popup(
        app,
        st,
        &format!("字幕调整（延迟 {delay:+.2}s · 大小 {pct}%）"),
        "subadj",
        labels,
        actions,
        x,
    );
}

pub fn open_aspect_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let cur = st
        .mpv
        .as_ref()
        .and_then(|m| m.prop_f64("video-aspect-override"))
        .unwrap_or(-2.0);
    let auto = cur < -1.5;
    let opts = [
        ("自动（原始比例）", "no", 0.0_f64),
        ("16:9 宽屏", "16:9", 16.0 / 9.0),
        ("4:3 传统", "4:3", 4.0 / 3.0),
        ("1.85:1", "1.85", 1.85),
        ("2.35:1 宽银幕", "2.35", 2.35),
        ("1:1 方形", "1", 1.0),
    ];
    let mut labels = Vec::new();
    let mut actions = Vec::new();
    for (label, val, ratio) in opts {
        let on = if val == "no" { auto } else { (cur - ratio).abs() < 0.001 };
        let mark = if on { "√ " } else { "    " };
        labels.push(format!("{mark}{label}"));
        actions.push(MenuAction::SetAspect(val.to_string()));
    }
    set_popup(app, st, "画面比例", "aspect", labels, actions, x);
}

pub fn open_sync_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let ad = st
        .mpv
        .as_ref()
        .and_then(|m| m.prop_f64("audio-delay"))
        .unwrap_or(0.0);
    let labels = vec![
        "声音提前 0.1s".to_string(),
        "声音延后 0.1s".to_string(),
        "声音提前 0.5s".to_string(),
        "声音延后 0.5s".to_string(),
        "重置音画同步".to_string(),
    ];
    let actions = vec![
        MenuAction::AudioDelayStep(-0.1),
        MenuAction::AudioDelayStep(0.1),
        MenuAction::AudioDelayStep(-0.5),
        MenuAction::AudioDelayStep(0.5),
        MenuAction::AudioDelayReset,
    ];
    set_popup(app, st, &format!("音画同步（当前 {ad:+.2}s）"), "sync", labels, actions, x);
}

pub fn open_eq_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let (b, c, s) = if let Some(mpv) = st.mpv.as_ref() {
        (read_eq(mpv, "brightness"), read_eq(mpv, "contrast"), read_eq(mpv, "saturation"))
    } else {
        (0, 0, 0)
    };
    let labels = vec![
        "亮度 +5".to_string(),
        "亮度 -5".to_string(),
        "对比度 +5".to_string(),
        "对比度 -5".to_string(),
        "饱和度 +5".to_string(),
        "饱和度 -5".to_string(),
        "全部重置".to_string(),
    ];
    let actions = vec![
        MenuAction::EqStep("brightness".into(), 5.0),
        MenuAction::EqStep("brightness".into(), -5.0),
        MenuAction::EqStep("contrast".into(), 5.0),
        MenuAction::EqStep("contrast".into(), -5.0),
        MenuAction::EqStep("saturation".into(), 5.0),
        MenuAction::EqStep("saturation".into(), -5.0),
        MenuAction::EqReset,
    ];
    set_popup(
        app,
        st,
        &format!("画面调节（亮度 {b} · 对比 {c} · 饱和 {s}）"),
        "eq",
        labels,
        actions,
        x,
    );
}

pub fn open_audio_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let mut labels: Vec<String> = Vec::new();
    let mut actions: Vec<MenuAction> = Vec::new();
    if let Some(mpv) = st.mpv.as_ref() {
        let aid = mpv.prop_str("aid").unwrap_or_default();
        let count = mpv.prop_i64("track-list/count").unwrap_or(0);
        for i in 0..count.min(64) {
            if mpv.prop_str(&format!("track-list/{i}/type")).unwrap_or_default() != "audio" {
                continue;
            }
            let id = mpv
                .prop_str(&format!("track-list/{i}/id"))
                .unwrap_or_else(|| (i + 1).to_string());
            let title = mpv.prop_str(&format!("track-list/{i}/title")).unwrap_or_default();
            let lang = mpv.prop_str(&format!("track-list/{i}/lang")).unwrap_or_default();
            let ch = mpv.prop_i64(&format!("track-list/{i}/channels")).unwrap_or(0);
            let mut desc = if !title.trim().is_empty() {
                format!("音轨 {id} · {}", title.trim())
            } else if !lang.trim().is_empty() {
                format!("音轨 {id} ({lang})")
            } else {
                format!("音轨 {id}")
            };
            if ch > 0 {
                desc.push_str(&format!(" {ch}ch"));
            }
            let selected = mpv
                .prop_bool(&format!("track-list/{i}/selected"))
                .unwrap_or(aid == id);
            let mark = if selected { "√ " } else { "    " };
            labels.push(format!("{mark}{desc}"));
            actions.push(MenuAction::AudioTrack(id));
        }
    }
    if labels.is_empty() {
        show_notice(app, st, "当前没有可切换的音轨");
        return;
    }
    let n = labels.len();
    set_popup(
        app,
        st,
        &format!("音轨（共 {n} 条）"),
        "audio",
        labels,
        actions,
        x,
    );
}

pub fn open_media_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let labels = vec![
        "← 返回主菜单  (Esc)".to_string(),
        "音轨选择…  (B)".to_string(),
        "字幕轨选择…  (C)".to_string(),
        "字幕调整（延迟/大小/位置）…".to_string(),
        "加载外挂字幕…".to_string(),
        "截图  (S)".to_string(),
    ];
    let actions = vec![
        MenuAction::BackToContext,
        MenuAction::AudioMenu,
        MenuAction::SubMenu,
        MenuAction::SubAdjustMenu,
        MenuAction::SubAdd,
        MenuAction::Screenshot,
    ];
    set_popup(app, st, "音轨 / 字幕 / 截图", "media", labels, actions, x);
}

pub fn open_video_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let labels = vec![
        "← 返回主菜单  (Esc)".to_string(),
        "画面比例…  (A)".to_string(),
        "画面旋转 / 去隔行…".to_string(),
        "画面调节（亮度/对比度/饱和度）…".to_string(),
    ];
    let actions = vec![
        MenuAction::BackToContext,
        MenuAction::AspectMenu,
        MenuAction::RotateMenu,
        MenuAction::EqMenu,
    ];
    set_popup(app, st, "画面设置", "video", labels, actions, x);
}

/// 切换注册到系统「默认应用」候选列表（√ 表示已登记）。
/// Windows 10/11 强制默认关联需用户在系统设置里确认，注册成功后自动打开系统默认应用页。
fn toggle_default_app(app: &AppWindow, st: &mut PlayerState) {
    if default_app::is_registered() {
        match default_app::disable() {
            Ok(()) => show_notice(app, st, "已取消默认播放器注册（原默认播放器设置不受影响）"),
            Err(e) => show_notice(app, st, &format!("取消失败：{e}")),
        }
    } else {
        match default_app::enable() {
            Ok(()) => {
                let already_default = default_app::current_mp4_default_progid()
                    .map(|p| p.contains("HaiwanPlayer"))
                    .unwrap_or(false);
                if let Err(e) = default_app::open_system_default_apps() {
                    show_notice(app, st, &format!("已登记到系统应用列表，但打开设置页失败：{e}"));
                } else if already_default {
                    show_notice(app, st, "已登记，且你已是默认视频播放器");
                } else {
                    show_notice(app, st, "已加入系统列表！请在打开的系统窗口中选「海湾播放器」并设为默认（Win11 点「设为默认值」）");
                }
            }
            Err(e) => show_notice(app, st, &format!("注册失败：{e}")),
        }
    }
}

pub fn open_context_menu(app: &AppWindow, st: &mut PlayerState, x: f32) {
    let mark = if default_app::is_registered() { "√ " } else { "    " };
    let si_mark = if st.settings.single_instance { "√ " } else { "    " };
    let labels = vec![
        "音轨 / 字幕 / 截图…  (B / C / S)".to_string(),
        "音频设置（声道/设备/直通/同步）…".to_string(),
        "画面（比例/旋转/调节）…  (A)".to_string(),
        format!("循环模式：{}  (R)", st.settings.loop_mode.name()),
        "AB 循环（设 A/B 点）…  (N)".to_string(),
        "章节列表…  (, / .)".to_string(),
        "播放 / 暂停  (空格)".to_string(),
        "打开视频文件…  (O)".to_string(),
        "清除播放历史".to_string(),
        format!("{mark}设为默认视频播放器"),
        format!("{si_mark}单窗口模式（双击不开新窗）"),
        "停止后台磁力下载".to_string(),
        "清理临时下载缓存".to_string(),
    ];
    let actions = vec![
        MenuAction::MediaMenu,
        MenuAction::AudioAdvMenu,
        MenuAction::VideoMenu,
        MenuAction::LoopMenu,
        MenuAction::AbMenu,
        MenuAction::ChapterMenu,
        MenuAction::TogglePlay,
        MenuAction::OpenFile,
        MenuAction::ClearHistory,
        MenuAction::ToggleDefaultApp,
        MenuAction::ToggleSingleInstance,
        MenuAction::StopMagnetTask,
        MenuAction::CleanMagnetCache,
    ];
    set_popup(app, st, "海湾播放器", "ctx", labels, actions, x);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkey_split() {
        assert_eq!(split_hotkey("截图  (S)"), ("截图".into(), "S".into()));
        assert_eq!(split_hotkey("普通菜单项"), ("普通菜单项".into(), String::new()));
        assert_eq!(split_hotkey("项  (verylonghintmorethan12)"), ("项  (verylonghintmorethan12)".into(), String::new()));
    }

    #[test]
    fn chapter_window_bounds() {
        assert_eq!(chapter_window_range(5, 2, 12), (0, 5));
        assert_eq!(chapter_window_range(30, 0, 12), (0, 12));
        assert_eq!(chapter_window_range(30, 15, 12), (9, 21));
        assert_eq!(chapter_window_range(30, 29, 12), (18, 30));
    }

    #[test]
    fn chapter_lookup_by_time() {
        let times = [0.0, 60.0, 120.0];
        assert_eq!(chapter_idx_at_time(0.0, &times), 0);
        assert_eq!(chapter_idx_at_time(59.0, &times), 0);
        assert_eq!(chapter_idx_at_time(59.96, &times), 1); // 0.05 容差内算下一章
        assert_eq!(chapter_idx_at_time(999.0, &times), 2);
    }

    #[test]
    fn help_items_all_have_valid_hotkey_badge() {
        for row in HELP_ITEMS {
            let (label, hint) = split_hotkey(row);
            assert!(!label.is_empty(), "empty label for {row}");
            assert!(!hint.is_empty(), "help row did not split hotkey hint: {row}");
            assert!(!hint.contains('('));
        }
    }

    #[test]
    fn nav_stack_push_dedup_and_cap() {
        let mut s = Vec::new();
        push_nav_tag(&mut s, "");
        assert!(s.is_empty());
        push_nav_tag(&mut s, "ctx");
        push_nav_tag(&mut s, "ctx");
        assert_eq!(s, vec!["ctx"]);
        for i in 0..40 {
            push_nav_tag(&mut s, &format!("t{i}"));
        }
        assert_eq!(s.len(), POPUP_NAV_MAX);
        assert_eq!(s.last().map(String::as_str), Some("t39"));
    }

    #[test]
    fn action_kinds_are_disjoint_and_tags_have_openers() {
        let sub = [
            MenuAction::MediaMenu, MenuAction::AudioAdvMenu, MenuAction::ChannelMenu,
            MenuAction::AudioMenu, MenuAction::SubMenu, MenuAction::SubAdjustMenu,
        ];
        for a in sub {
            assert!(a.opens_submenu() && !a.keeps_open());
        }
        let keep = [
            MenuAction::HelpPick, MenuAction::ChannelMode("auto".into()),
            MenuAction::SetDevice("auto".into()), MenuAction::SetAspect("no".into()),
            MenuAction::SubDelayStep(0.1), MenuAction::EqReset,
        ];
        for a in keep {
            assert!(a.keeps_open() && !a.opens_submenu());
        }
        for tag in [
            "ctx", "media", "video", "help", "sub", "audio", "audadv", "chmode", "aodev",
            "spdif", "loop", "ab", "chapter", "subadj", "aspect", "sync", "eq", "rotate",
        ] {
            assert!(menu_opener_for_tag(tag).is_some(), "missing opener for tag {tag}");
        }
        assert!(menu_opener_for_tag("unknown-tag").is_none());
    }
}
