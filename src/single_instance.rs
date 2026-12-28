//! 单窗口模式：同便携根目录下已有播放器运行时，新启动进程把双击的文件通过
//! `WM_COPYDATA` 发给主实例的隐藏 message-only 窗口后自动退出，不再新开窗口。
//!
//! 隔离设计：
//! - 互斥体与 IPC 窗口类名都带便携根目录（`app_root_dir()`，含 `HAIWAN_HOME`）的哈希，
//!   因此同一个播放器目录下双击复用同一窗口；不同 `HAIWAN_HOME` 或不同目录的副本互不影响，
//!   不会破坏多实例隔离测试。
//! - 发送端设 3 秒超时且 `SMTO_ABORTIFHUNG`，主实例卡死时新实例自动降级正常启动。

use std::collections::VecDeque;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const WM_COPYDATA: u32 = 0x004A;
const COPYDATA_MAGIC: usize = 0x4849_5731; // "HWI1"
const ERROR_ALREADY_EXISTS: u32 = 183;
const SMTO_ABORTIFHUNG: u32 = 0x0002;
const HWND_MESSAGE: isize = -3;

static MUTEX_HANDLE: AtomicIsize = AtomicIsize::new(0);
static SERVER_HWND: AtomicIsize = AtomicIsize::new(0);

fn pending_queue() -> &'static Mutex<VecDeque<Vec<PathBuf>>> {
    static Q: OnceLock<Mutex<VecDeque<Vec<PathBuf>>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn scope_hash() -> u64 {
    let mut s = crate::store::app_root_dir().to_string_lossy().replace('/', "\\").to_lowercase();
    while s.ends_with('\\') && s.len() > 3 {
        s.pop();
    }
    scope_hash_of(&s)
}

/// FNV-1a 64：确定性哈希，纯函数便于测试
pub fn scope_hash_of(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn mutex_name() -> String {
    format!("Local\\HaiwanPlayer.SingleInstance.{:016x}", scope_hash())
}

fn ipc_class_name() -> String {
    format!("HaiwanPlayerIpc.{:016x}", scope_hash())
}

fn ipc_window_title() -> String {
    format!("HaiwanPlayerIPCWindow.{:016x}", scope_hash())
}

/// 路径列表编码为换行分隔文本（Windows 文件名禁止包含换行符，分隔绝对安全）
pub fn encode_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn decode_paths(text: &str) -> Vec<PathBuf> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// 供纯逻辑测试：判断目标路径在列表中的位置（支持规范化后的大小写不敏感比较，Windows 路径不区分大小写）
pub fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

pub fn find_existing_index(list: &[PathBuf], target: &Path) -> Option<usize> {
    list.iter().position(|p| same_path(p, target))
}

/// 插入一项到 `at` 后，原下标 `idx` 的新位置（>= at 的向后挪一位）
pub fn shift_index_after_insert(idx: Option<usize>, at: usize) -> Option<usize> {
    idx.map(|i| if i >= at { i + 1 } else { i })
}

/// 纯函数：模拟「在当前播放项之后插入新双击的文件并播放首个目标；已在列表中则复用不重复插入」
/// 返回 (插入位置序列用于修正 current/loaded, 最终播放目标下标)。
#[cfg(test)]
pub fn compute_insert_positions(
    existing: &[PathBuf],
    current: Option<usize>,
    incoming: &[PathBuf],
) -> (Vec<usize>, usize) {
    let mut list = existing.to_vec();
    let mut pos = current
        .filter(|i| *i < list.len())
        .map(|i| i + 1)
        .unwrap_or(list.len());
    let mut inserted_at = Vec::new();
    let mut play_idx: Option<usize> = None;

    for p in incoming {
        if let Some(found) = find_existing_index(&list, p) {
            if play_idx.is_none() {
                play_idx = Some(found);
            }
        } else {
            list.insert(pos, p.clone());
            inserted_at.push(pos);
            if play_idx.is_none() {
                play_idx = Some(pos);
            }
            pos += 1;
        }
    }
    let fallback = current.unwrap_or(0).min(list.len().saturating_sub(1));
    (inserted_at, play_idx.unwrap_or(fallback))
}

#[repr(C)]
struct WndClassExW {
    cb_size: u32,
    style: u32,
    lpfn_wnd_proc: usize,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: isize,
    h_icon: isize,
    h_cursor: isize,
    hbr_background: isize,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
    h_icon_sm: isize,
}

#[repr(C)]
struct CopyDataStruct {
    dw_data: usize,
    cb_data: u32,
    lp_data: *const c_void,
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateMutexW(attrs: *mut c_void, initial_owner: i32, name: *const u16) -> isize;
    fn GetLastError() -> u32;
    fn CloseHandle(h: isize) -> i32;
    fn GetModuleHandleW(name: *const u16) -> isize;
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassExW(wc: *const WndClassExW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: isize,
        menu: isize,
        instance: isize,
        param: *mut c_void,
    ) -> isize;
    fn DefWindowProcW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn FindWindowExW(parent: isize, child_after: isize, class_name: *const u16, window_name: *const u16) -> isize;
    fn SendMessageTimeoutW(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
        flags: u32,
        timeout: u32,
        result: *mut usize,
    ) -> isize;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

extern "system" fn ipc_wnd_proc(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize {
    if msg == WM_COPYDATA && lparam != 0 {
        unsafe {
            let cds = &*(lparam as *const CopyDataStruct);
            if cds.dw_data == COPYDATA_MAGIC && !cds.lp_data.is_null() && cds.cb_data >= 2 && cds.cb_data <= 4 * 1024 * 1024 {
                let n = (cds.cb_data / 2) as usize;
                let slice = std::slice::from_raw_parts(cds.lp_data as *const u16, n);
                let end = slice.iter().position(|u| *u == 0).unwrap_or(slice.len());
                let text = String::from_utf16_lossy(&slice[..end]);
                let paths: Vec<PathBuf> = decode_paths(&text)
                    .into_iter()
                    .map(|p| crate::util::to_abs(p))
                    .collect();
                let mut q = pending_queue().lock().unwrap_or_else(|e| e.into_inner());
                q.push_back(paths);
            }
        }
        return 1;
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// 主实例启动时调用一次：创建命名互斥体与隐藏 message-only 接收窗口。
/// 必须在主线程（Slint 事件循环所在线程）调用，保证跨进程 SendMessage 能派发本窗口 WndProc。
pub fn start_server() {
    unsafe {
        if MUTEX_HANDLE.load(Ordering::Relaxed) == 0 {
            let mname = wide(&mutex_name());
            let h = CreateMutexW(std::ptr::null_mut(), 0, mname.as_ptr());
            if h != 0 {
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    // 已有更早的主实例持有互斥体（例如关闭单窗口模式期间新开的窗口）：
                    // 不持有该 mutex、不创建同名 IPC 窗口，避免抢占发给主实例的双击消息。
                    CloseHandle(h);
                    return;
                }
                MUTEX_HANDLE.store(h, Ordering::Relaxed);
            }
        }
        if SERVER_HWND.load(Ordering::Relaxed) != 0 {
            return;
        }
        let cname = wide(&ipc_class_name());
        let wtitle = wide(&ipc_window_title());
        let hinst = GetModuleHandleW(std::ptr::null());
        let wc = WndClassExW {
            cb_size: std::mem::size_of::<WndClassExW>() as u32,
            style: 0,
            lpfn_wnd_proc: ipc_wnd_proc as *const () as usize,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: 0,
            h_cursor: 0,
            hbr_background: 0,
            lpsz_menu_name: std::ptr::null(),
            lpsz_class_name: cname.as_ptr(),
            h_icon_sm: 0,
        };
        // 类已存在（同进程重复初始化）忽略错误
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            0,
            cname.as_ptr(),
            wtitle.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            0,
            hinst,
            std::ptr::null_mut(),
        );
        if hwnd != 0 {
            SERVER_HWND.store(hwnd, Ordering::Relaxed);
        }
    }
}

/// 取走主实例收到的新一批双击文件（由 tick 每 100ms 消费）
pub fn take_pending_batches() -> Vec<Vec<PathBuf>> {
    let mut q = pending_queue().lock().unwrap_or_else(|e| e.into_inner());
    q.drain(..).collect()
}

/// 新进程启动时调用：若同便携目录已有主实例，把文件列表发给它并返回 true（调用方应立即退出）。
/// 若本进程成为第一个实例，持有互斥体并返回 false。
pub fn try_forward(files: &[PathBuf]) -> bool {
    unsafe {
        let mname = wide(&mutex_name());
        let h = CreateMutexW(std::ptr::null_mut(), 0, mname.as_ptr());
        if h == 0 {
            return false; // 互斥体创建失败不阻塞软件启动
        }
        if GetLastError() != ERROR_ALREADY_EXISTS {
            // 第一个实例：持有 mutex（若已有 start_server 预存句柄则关掉重复句柄）
            let prev = MUTEX_HANDLE.swap(h, Ordering::Relaxed);
            if prev != 0 {
                CloseHandle(prev);
            }
            return false;
        }

        // 已有主实例：查找隐藏接收窗口（主实例刚启动时窗口可能晚几百毫秒建好，重试等待）
        let wtitle = wide(&ipc_window_title());
        let mut found = 0isize;
        for _ in 0..20 {
            let hwnd = FindWindowExW(HWND_MESSAGE, 0, std::ptr::null(), wtitle.as_ptr());
            if hwnd != 0 {
                found = hwnd;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        if found == 0 {
            CloseHandle(h);
            return false; // 找不到主实例接收窗口（可能僵死），降级正常新开窗口
        }

        let payload = wide(&encode_paths(files));
        let byte_len = (payload.len() * 2) as u32;
        let cds = CopyDataStruct {
            dw_data: COPYDATA_MAGIC,
            cb_data: byte_len,
            lp_data: payload.as_ptr() as *const c_void,
        };
        let mut reply: usize = 0;
        let sent = SendMessageTimeoutW(
            found,
            WM_COPYDATA,
            0,
            &cds as *const CopyDataStruct as isize,
            SMTO_ABORTIFHUNG,
            3000,
            &mut reply,
        );
        CloseHandle(h);
        sent != 0 && reply == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_hash_distinguishes_roots() {
        assert_eq!(scope_hash_of("d:\\haiwan"), scope_hash_of("d:\\haiwan"));
        assert_ne!(scope_hash_of("d:\\haiwan-a"), scope_hash_of("d:\\haiwan-b"));
    }

    #[test]
    fn paths_roundtrip_with_unicode_and_spaces() {
        let input = vec![
            PathBuf::from("D:\\电影\\我的 视频 (1).mp4"),
            PathBuf::from("E:\\clips\\clip-2.mkv"),
        ];
        assert_eq!(decode_paths(&encode_paths(&input)), input);
        assert!(decode_paths(&encode_paths(&[])).is_empty());
    }

    #[test]
    fn insert_after_current_keeps_existing_and_play_new() {
        let exist = vec![PathBuf::from("a.mp4"), PathBuf::from("b.mp4"), PathBuf::from("c.mp4")];
        // 当前播 b（idx=1），双击 d：插在 b 后面（位置 2），b 前不变，c 后移到 3，播放目标 2
        let (ins, play) = compute_insert_positions(&exist, Some(1), &[PathBuf::from("d.mp4")]);
        assert_eq!(ins, vec![2]);
        assert_eq!(play, 2);
        assert_eq!(shift_index_after_insert(Some(1), ins[0]), Some(1));
        assert_eq!(shift_index_after_insert(Some(2), ins[0]), Some(3));
    }

    #[test]
    fn already_in_list_reuses_without_duplicate() {
        let exist = vec![PathBuf::from("a.mp4"), PathBuf::from("b.mp4")];
        let (ins, play) = compute_insert_positions(&exist, Some(0), &[PathBuf::from("B.MP4")]);
        assert!(ins.is_empty(), "已存在的文件不应重复插入");
        assert_eq!(play, 1);
    }
}
