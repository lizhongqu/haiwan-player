use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::VecModel;

use crate::menu::MenuAction;
use crate::mpv::Mpv;
use crate::settings::Settings;
use crate::store::{load_history, HistoryEntry};
use crate::torrent::TorrentEngine;
use crate::{win32, AppWindow, PlaylistItem};

pub const BAR_HEIGHT: f32 = 84.0;
/// 磁力输入面板展开时，需要从 mpv 子窗口可见区域底部裁出的总高度（逻辑像素）
pub const MAGNET_RESERVE: f32 = 204.0;
/// 播放列表侧栏宽度（逻辑像素），需与 ui/app.slint 中一致
pub const PANEL_WIDTH: f32 = 240.0;
/// 历史记录最多保存条数
pub const HISTORY_MAX: usize = 500;
/// 全屏时控制栏无操作自动隐藏的时间
pub const FS_BAR_IDLE: Duration = Duration::from_secs(3);

/// mpv 子窗口最近一次应用的区域裁剪状态（用于只在变化时重设 SetWindowRgn）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipState {
    pub w: i32,
    pub h: i32,
    pub bottom_clip: i32,
    pub hole: Option<(i32, i32, i32, i32)>,
}

impl Default for ClipState {
    fn default() -> Self {
        Self { w: 0, h: 0, bottom_clip: -1, hole: None }
    }
}

pub struct PlayerState {
    pub mpv: Option<Mpv>,
    pub window_hwnd: isize,
    pub mpv_hwnd: Option<isize>,
    pub mpv_failed: bool,
    pub has_video: bool,
    /// mpv 窗口是否已显示
    pub shown: bool,
    /// 用户是否正在拖动进度条
    pub seek_dragging: bool,
    /// 刚发出跳转后的短暂保护期：(目标时间秒, 发出时刻)。
    /// 期间 mpv 的 time-pos 可能还是跳转前的旧值，跳过进度条回写，避免先回跳再跳过去
    pub seek_guard: Option<(f64, Instant)>,
    /// 上一次裁剪区域（含底部裁剪与弹出菜单挖孔）
    pub last_clip: ClipState,
    /// 播放列表侧栏占用的物理像素宽度
    pub panel_px: i32,
    /// 播放列表（绝对路径）
    pub playlist: Vec<PathBuf>,
    /// 界面列表模型
    pub model: Rc<VecModel<PlaylistItem>>,
    /// 当前选中的播放列表下标
    pub current: Option<usize>,
    /// 已加载进 mpv 的下标
    pub loaded: Option<usize>,
    pub fullscreen: bool,
    pub playlist_open: bool,
    /// 上一次 tick 是否处于播放结束状态（用于检测“刚播完”并自动下一首）
    pub last_eof: bool,
    /// 全屏时控制栏是否显示（窗口模式下恒为 true）
    pub bar_visible: bool,
    /// 最后一次用户操作（鼠标移动 / 按键）的时间，用于全屏控制栏自动隐藏
    pub last_activity: Instant,
    /// 上一次轮询到的鼠标位置
    pub last_cursor: (i32, i32),
    /// 全屏控制栏隐藏时是否已隐藏鼠标指针（ShowCursor 是计数器，需配对调用）
    pub cursor_hidden: bool,
    /// 静音状态（与 mpv 同步）
    pub muted: bool,
    /// 磁力链接播放引擎（首次使用时才创建）
    pub torrent: Option<TorrentEngine>,
    /// 磁力请求序号（递增，用于区分新旧任务）
    pub torrent_req: u64,
    /// 当前是否处于磁力流播放状态
    pub streaming: bool,
    /// 正在解析/缓冲的磁力视频标题（面板里显示缓冲进度用）
    pub magnet_title: String,
    /// 通用弹出菜单当前各项对应的动作（与 popup-items 下标一一对应）
    pub popup_actions: Vec<MenuAction>,
    /// 弹出菜单导航历史栈（存菜单 tag，供 Esc / 返回按钮逐级退回父级菜单）
    pub popup_nav: Vec<String>,
    /// 本地文件播放历史
    pub history: Vec<HistoryEntry>,
    pub last_hist_save: Instant,
    /// 待执行的断点续播：(播放列表下标, 目标秒数, 发起时刻)
    pub resume: Option<(usize, f64, Instant)>,
    /// 临时提示（截图已保存 / 已续播等）的过期时间
    pub notice_until: Option<Instant>,
    /// 上次关闭弹出菜单的时刻：关闭瞬间松手事件可能穿透到画面，短时间内忽略画面单击暂停
    pub last_popup_closed: Option<Instant>,
    /// 持久化的常用播放偏好（循环模式、声道模式、字幕偏移等都以 settings 字段为准）
    pub settings: Settings,
    /// 字幕位置偏移之外的基准 sub-pos（由底部裁剪决定）
    pub base_sub_pos: f32,
    /// 单曲循环 seek 回开头后的短暂冷却，防止 mpv 尚未退出 EOF 态时重复触发
    pub eof_cooldown: Option<Instant>,
    /// 上次回读 mpv 属性并同步 settings.txt 的时刻
    pub last_settings_sync: Instant,
}

impl PlayerState {
    pub fn new(playlist: Vec<PathBuf>) -> Self {
        let current = if playlist.is_empty() { None } else { Some(0) };
        Self {
            mpv: None,
            window_hwnd: 0,
            mpv_hwnd: None,
            mpv_failed: false,
            has_video: false,
            shown: false,
            seek_dragging: false,
            seek_guard: None,
            last_clip: ClipState::default(),
            panel_px: 0,
            playlist,
            model: Rc::new(VecModel::from(Vec::<PlaylistItem>::new())),
            current,
            loaded: None,
            fullscreen: false,
            playlist_open: false,
            last_eof: false,
            bar_visible: true,
            last_activity: Instant::now(),
            last_cursor: (-1, -1),
            cursor_hidden: false,
            muted: false,
            torrent: None,
            torrent_req: 0,
            streaming: false,
            magnet_title: String::new(),
            popup_actions: Vec::new(),
            popup_nav: Vec::new(),
            history: load_history(),
            last_hist_save: Instant::now(),
            resume: None,
            notice_until: None,
            last_popup_closed: None,
            settings: Settings::load(),
            base_sub_pos: 96.0,
            eof_cooldown: None,
            last_settings_sync: Instant::now(),
        }
    }
}

/// 控制鼠标指针显示/隐藏（ShowCursor 使用全局计数，只在状态变化时调用，保证配对）
pub fn set_cursor_visible(visible: bool, st: &mut PlayerState) {
    if visible && st.cursor_hidden {
        unsafe { win32::ShowCursor(1) };
        st.cursor_hidden = false;
    } else if !visible && !st.cursor_hidden {
        unsafe { win32::ShowCursor(0) };
        st.cursor_hidden = true;
    }
}

/// 记录一次用户操作：重置全屏控制栏的自动隐藏计时，隐藏状态下则重新唤出
pub fn mark_activity(app: &AppWindow, st: &mut PlayerState) {
    st.last_activity = Instant::now();
    set_cursor_visible(true, st);
    if st.fullscreen && !st.bar_visible {
        st.bar_visible = true;
        app.set_bar_visible(true);
    }
}
