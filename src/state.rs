use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::VecModel;

use crate::menu::MenuAction;
use crate::mpv::Mpv;
use crate::settings::Settings;
use crate::store::{load_history, HistoryEntry};
use crate::torrent::TorrentEngine;
use crate::{win32, AppWindow, MagnetTaskItem, PlaylistItem};

pub const BAR_HEIGHT: f32 = 84.0;
/// 磁力输入面板展开时，需要从 mpv 子窗口可见区域底部裁出的总高度（逻辑像素）
pub const MAGNET_RESERVE: f32 = 204.0;
/// 播放列表侧栏宽度（逻辑像素），需与 ui/app.slint 中一致
pub const PANEL_WIDTH: f32 = 240.0;
/// 全屏浮动播放列表宽度与边距（逻辑像素），需与 ui/app.slint 的 fs-playlist-* 同步
pub const FS_PANEL_WIDTH: f32 = 268.0;
pub const FS_PANEL_MARGIN: f32 = 16.0;
pub const FS_PANEL_TOP: f32 = 16.0;
/// 历史记录最多保存条数
pub const HISTORY_MAX: usize = 500;
/// 全屏时控制栏无操作自动隐藏的时间
pub const FS_BAR_IDLE: Duration = Duration::from_secs(3);

/// mpv 子窗口最近一次应用的区域状态（尺寸 + 所有挖孔矩形；全屏下底栏也靠挖孔让出，子窗口高度恒定）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipState {
    pub w: i32,
    pub h: i32,
    pub holes: Vec<(i32, i32, i32, i32)>,
}

impl Default for ClipState {
    fn default() -> Self {
        Self { w: 0, h: 0, holes: Vec::new() }
    }
}

/// 磁力任务在侧栏中的显示状态
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MagnetStatus {
    Parsing,
    Checking,
    Buffering,
    Downloading,
    Paused,
    Ready,
    Archiving,
    Finished,
    Failed,
}

/// 下载完成后等待文件句柄释放并归档到 downloads/ 的待办
#[derive(Clone, Debug)]
pub struct PendingArchive {
    pub req: u64,
    pub hash: String,
    pub title: String,
    pub magnet: String,
    pub src: PathBuf,
    pub resume_pos: Option<f64>,
    pub attempts: u32,
}

/// 一条磁力任务（侧栏常驻显示，切走本地视频或重启后依然可找回）
#[derive(Clone, Debug)]
pub struct MagnetTask {
    /// 关联的后台引擎请求号；0 表示当前没有活跃下载
    pub req: u64,
    pub hash: String,
    pub magnet: String,
    pub title: String,
    pub status: MagnetStatus,
    pub loaded: u64,
    pub total: u64,
    pub speed_bps: u64,
    pub error: String,
    /// 归档后的本地视频路径（已完成时可用）
    pub local_path: Option<PathBuf>,
    /// librqbit 的临时下载子目录名（通常是种子名，非 info-hash）
    pub cache_dir: Option<String>,
    /// 当前会话的本地 HTTP 流地址（引擎停止后失效）
    pub stream_url: Option<String>,
    /// 是否正在后台占用 BT 引擎下载（决定关窗是否驻留、清缓存是否跳过）
    pub active: bool,
}

impl MagnetTask {
    /// 侧栏显示用的进度文本：如 "42% · 8.3MB/s" / "已缓存" / "解析中"
    pub fn progress_text(&self) -> String {
        if self.status == MagnetStatus::Finished {
            return "已缓存".into();
        }
        if self.status == MagnetStatus::Failed {
            return "失败".into();
        }
        if self.status == MagnetStatus::Parsing {
            return "解析中…".into();
        }
        if self.status == MagnetStatus::Paused {
            return "已暂停".into();
        }
        if self.status == MagnetStatus::Archiving {
            return "归档中…".into();
        }
        let pct = if self.total > 0 {
            (self.loaded as f64 * 100.0 / self.total as f64).round() as u32
        } else {
            0
        };
        if self.status == MagnetStatus::Checking {
            return format!("校验中 {pct}%");
        }
        if self.speed_bps > 0 {
            format!("{pct}% · {}/s", crate::util::fmt_size(self.speed_bps))
        } else {
            format!("{pct}%")
        }
    }

    pub fn progress_ratio(&self) -> f32 {
        if self.status == MagnetStatus::Finished {
            return 1.0;
        }
        if self.total > 0 {
            (self.loaded as f64 / self.total as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }

    pub fn to_ui(&self, active_stream: bool) -> MagnetTaskItem {
        let name = if self.title.is_empty() {
            format!("磁力 {}", self.hash.chars().take(8).collect::<String>())
        } else {
            self.title.clone()
        };
        MagnetTaskItem {
            name: name.into(),
            status: self.progress_text().into(),
            progress: self.progress_ratio(),
            active: active_stream,
        }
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
    /// 磁力任务列表（下载中/已缓存常驻，切换视频或重启后仍可找回）
    pub magnet_tasks: Vec<MagnetTask>,
    /// 磁力任务界面模型
    pub magnet_model: Rc<VecModel<MagnetTaskItem>>,
    /// 侧栏「磁力任务」分区是否展开
    pub magnet_list_open: bool,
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
    /// 字幕位置偏移之外的基准 sub-pos（窗口模式 96.0；全屏按裁剪后可见高度换算，避免字幕被底栏挡住）
    pub base_sub_pos: f32,
    /// 单曲循环 seek 回开头后的短暂冷却，防止 mpv 尚未退出 EOF 态时重复触发
    pub eof_cooldown: Option<Instant>,
    /// 上次回读 mpv 属性并同步 settings.txt 的时刻
    pub last_settings_sync: Instant,
    /// 进程启动时刻（延迟 mpv 初始化，让 Slint 先画出首帧再干重活）
    pub started_at: Instant,
    /// mpv 刚初始化/刚加载文件的重负载窗口截止时刻（期间降低属性轮询频率，减少 mpv 核心锁争抢）
    pub mpv_busy_until: Option<Instant>,
    /// 上一次轮询 mpv 属性的时刻
    pub last_info_poll: Instant,
    /// 冷启动主窗口是否已正式亮出（亮窗前保持隐藏，先备好 mpv 与首帧，杜绝透明边框）
    pub initial_revealed: bool,
    /// 亮窗阶段：0 未开始（窗口隐藏）；1 屏幕外预热呈现中；2 已移回屏幕原位显示
    pub reveal_stage: u8,
    /// 移回屏幕时的窗口外框左上角坐标
    pub reveal_restore_pos: (i32, i32),
    /// 窗口在屏幕外亮出的起始时刻
    pub reveal_offscreen_at: Option<Instant>,
    /// mpv 实例创建完成的时刻（用于冷启动亮窗时机判断）
    pub mpv_init_done_at: Option<Instant>,
    /// 是否正处于“有磁力任务时关窗驻留后台”的隐藏状态
    pub bg_resident: bool,
    /// 进入后台驻留时是否由我们暂停了 mpv（唤醒时恢复播放）
    pub bg_paused_playback: bool,
    /// 磁力下载任务是否活跃（含解析中、下载中；完成/失败/手动停止后置 false）
    pub magnet_downloading: bool,
    /// Ready 事件到达后是否自动开始播放（用户已切去本地播放或窗口驻留后台时为 false）
    pub magnet_autoplay: bool,
    /// 用户是否手动暂停了磁力下载
    pub magnet_dl_paused: bool,
    /// 本地磁力流就绪地址与标题（延迟播放/后台唤醒续播用）
    pub magnet_stream_url: Option<(String, String)>,
    /// 最近一次磁力下载进度文本（如 "42% · 1.2MB/s"），用于托盘提示
    pub magnet_progress_text: String,
    /// 上次写给托盘的 tooltip（只在内容变化时调 set_tooltip）
    pub last_tray_tip: String,
    /// 系统托盘图标实例（隐藏驻留时保持存活并显示，正常退出时 drop）
    pub tray: Option<crate::tray::TrayIcon>,
    /// 托盘图标当前是否已显示（避免常态 tick 每 100ms 重复 hide/show）
    pub tray_visible: bool,
    /// 下载完成后待归档到 downloads/ 的任务（等待 BT/HTTP 句柄释放）
    pub pending_archive: Option<PendingArchive>,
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
            magnet_tasks: Vec::new(),
            magnet_model: Rc::new(VecModel::from(Vec::<MagnetTaskItem>::new())),
            magnet_list_open: true,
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
            started_at: Instant::now(),
            mpv_busy_until: None,
            last_info_poll: Instant::now(),
            initial_revealed: false,
            reveal_stage: 0,
            reveal_restore_pos: (0, 0),
            reveal_offscreen_at: None,
            mpv_init_done_at: None,
            bg_resident: false,
            bg_paused_playback: false,
            magnet_downloading: false,
            magnet_autoplay: false,
            magnet_dl_paused: false,
            magnet_stream_url: None,
            magnet_progress_text: String::new(),
            last_tray_tip: String::new(),
            tray: None,
            tray_visible: false,
            pending_archive: None,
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
