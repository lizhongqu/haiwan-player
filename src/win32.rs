//! 极简 Win32 窗口操作封装（窗口控制、可见区域裁剪 + 文件拖放）

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;

pub type Hwnd = isize;
pub type Hrgn = isize;

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

pub const SW_HIDE: i32 = 0;
pub const SW_SHOW: i32 = 5;
pub const SWP_NOZORDER: u32 = 0x0004;
pub const SWP_NOACTIVATE: u32 = 0x0010;
pub const SWP_NOSIZE: u32 = 0x0001;

pub const RDW_INVALIDATE: u32 = 0x0001;
pub const RDW_ERASE: u32 = 0x0004;
pub const RDW_ALLCHILDREN: u32 = 0x0080;

pub const IMAGE_ICON: u32 = 1;
pub const WM_SETICON: u32 = 0x0080;
pub const ICON_SMALL: usize = 0;
pub const ICON_BIG: usize = 1;

#[link(name = "kernel32")]
extern "system" {
    pub fn GetModuleHandleW(name: *const u16) -> isize;
}

const GWLP_WNDPROC: i32 = -4;
const WM_DROPFILES: u32 = 0x0233;
const WM_RBUTTONDOWN: u32 = 0x0204;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_ERASEBKGND: u32 = 0x0014;

#[link(name = "user32")]
extern "system" {
    pub fn FindWindowExW(
        parent: Hwnd,
        child_after: Hwnd,
        class_name: *const u16,
        window_name: *const u16,
    ) -> Hwnd;
    pub fn SetWindowPos(
        hwnd: Hwnd,
        insert_after: Hwnd,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    pub fn ShowWindow(hwnd: Hwnd, cmd: i32) -> i32;
    pub fn SetForegroundWindow(hwnd: Hwnd) -> i32;
    pub fn GetClientRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
    pub fn GetWindowRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
    pub fn EnableWindow(hwnd: Hwnd, enable: i32) -> i32;
    pub fn GetCursorPos(pt: *mut Point) -> i32;
    pub fn ShowCursor(show: i32) -> i32;
    pub fn LoadImageW(
        hinst: isize,
        name: *const u16,
        kind: u32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> isize;
    pub fn SendMessageW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
    pub fn SetWindowRgn(hwnd: Hwnd, rgn: Hrgn, redraw: i32) -> i32;
    pub fn GetWindowRgn(hwnd: Hwnd, rgn: Hrgn) -> i32;
    pub fn IsWindow(hwnd: Hwnd) -> i32;
    pub fn IsWindowVisible(hwnd: Hwnd) -> i32;
    pub fn InvalidateRect(hwnd: Hwnd, rect: *const Rect, erase: i32) -> i32;
    pub fn RedrawWindow(hwnd: Hwnd, rect: *const Rect, rgn: Hrgn, flags: u32) -> i32;
    pub fn GetParent(hwnd: Hwnd) -> Hwnd;
    pub fn ClientToScreen(hwnd: Hwnd, pt: *mut Point) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateRectRgn(left: i32, top: i32, right: i32, bottom: i32) -> Hrgn;
    fn CombineRgn(dst: Hrgn, src1: Hrgn, src2: Hrgn, mode: i32) -> i32;
    fn DeleteObject(obj: Hrgn) -> i32;
    fn CreateSolidBrush(colorref: u32) -> isize;
}

#[link(name = "user32")]
extern "system" {
    // ---- 文件拖放（WM_DROPFILES 老机制，作为兜底） ----
    fn DragAcceptFiles(hwnd: Hwnd, accept: i32);
    fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, new_long: isize) -> isize;
    fn CallWindowProcW(
        proc: isize,
        hwnd: Hwnd,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize;
    fn DefWindowProcW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
    pub fn ScreenToClient(hwnd: Hwnd, pt: *mut Point) -> i32;
    fn FillRect(hdc: isize, rect: *const Rect, brush: isize) -> i32;
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct SystemTime {
    pub year: u16,
    pub month: u16,
    pub day_of_week: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub milliseconds: u16,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetLocalTime(t: *mut SystemTime);
}

/// 本地时间戳（文件名用：YYYYMMDD-HHMMSS）
pub fn local_stamp() -> String {
    let mut t = SystemTime::default();
    unsafe { GetLocalTime(&mut t) };
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    )
}

#[link(name = "shell32")]
extern "system" {
    fn DragQueryFileW(hdrop: isize, file_index: u32, file: *mut u16, cch: u32) -> u32;
    fn DragFinish(hdrop: isize);
}

#[link(name = "ole32")]
extern "system" {
    // OLE 拖放目标：winit 0.30 创建窗口时已注册它自己的目标（资源管理器拖文件进来
    // 走的是 OLE IDropTarget，不会发 WM_DROPFILES），我们撤掉它换成自己的实现。
    fn RevokeDragDrop(hwnd: Hwnd) -> i32;
    fn RegisterDragDrop(hwnd: Hwnd, target: *mut c_void) -> i32;
    fn ReleaseStgMedium(medium: *mut StgMedium);
}

const CF_HDROP: u16 = 15;
const DVASPECT_CONTENT: u32 = 1;
const TYMED_HGLOBAL: u32 = 1;
const DROPEFFECT_NONE: u32 = 0;
const DROPEFFECT_COPY: u32 = 1;
const S_OK: i32 = 0;
const E_NOINTERFACE: i32 = 0x8000_4002u32 as i32;

const IID_IUNKNOWN: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46];
const IID_IDROPTARGET: [u8; 16] =
    [0x22, 0x01, 0, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46];

#[repr(C)]
struct PointL {
    x: i32,
    y: i32,
}

#[repr(C)]
struct FormatEtc {
    cf_format: u16,
    ptd: *mut c_void,
    dw_aspect: u32,
    lindex: i32,
    tymed: u32,
}

#[repr(C)]
struct StgMedium {
    tymed: u32,
    u: *mut c_void,
    p_unk_for_release: *mut c_void,
}

/// COM 对象的 vtable 布局：IUnknown + IDropTarget
#[repr(C)]
struct DropTargetVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const u8, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    drag_enter: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        u32,
        *const PointL,
        *mut u32,
    ) -> i32,
    drag_over: unsafe extern "system" fn(*mut c_void, u32, *const PointL, *mut u32) -> i32,
    drag_leave: unsafe extern "system" fn(*mut c_void) -> i32,
    drop: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        u32,
        *const PointL,
        *mut u32,
    ) -> i32,
}

#[repr(C)]
struct DropTarget {
    vtbl: *const DropTargetVtbl,
    refcount: AtomicUsize,
}

/// 当前拖动是否是可接受的文件（决定鼠标拖放光标）
static CURSOR_EFFECT: AtomicU32 = AtomicU32::new(DROPEFFECT_NONE);

/// 从 IDataObject 里取 CF_HDROP 文件路径列表；不是文件拖放时返回 None
unsafe fn extract_dropped_paths(data_obj: *mut c_void) -> Option<Vec<PathBuf>> {
    if data_obj.is_null() {
        return None;
    }
    // IDataObject vtable: IUnknown(0,1,2) 之后第 3 个是 GetData
    let vtbl = *(data_obj as *const *const usize);
    let get_data: unsafe extern "system" fn(*mut c_void, *const FormatEtc, *mut StgMedium) -> i32 =
        std::mem::transmute(*vtbl.add(3));

    let fmt = FormatEtc {
        cf_format: CF_HDROP,
        ptd: std::ptr::null_mut(),
        dw_aspect: DVASPECT_CONTENT,
        lindex: -1,
        tymed: TYMED_HGLOBAL,
    };
    let mut medium: StgMedium = std::mem::zeroed();
    if get_data(data_obj, &fmt, &mut medium) < 0 {
        return None;
    }

    let hdrop = medium.u as isize;
    let mut paths = Vec::new();
    if hdrop != 0 {
        let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, std::ptr::null_mut(), 0) as usize;
            if len == 0 {
                continue;
            }
            let mut buf: Vec<u16> = vec![0; len + 1];
            let n = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), (len + 1) as u32) as usize;
            if n > 0 {
                buf.truncate(n);
                paths.push(PathBuf::from(String::from_utf16_lossy(&buf)));
            }
        }
    }
    // 释放 STGMEDIUM（TYMED_HGLOBAL 下会 GlobalFree 掉 HDROP）
    ReleaseStgMedium(&mut medium);
    Some(paths)
}

unsafe extern "system" fn dt_query_interface(
    this: *mut c_void,
    riid: *const u8,
    ppv: *mut *mut c_void,
) -> i32 {
    let g = std::slice::from_raw_parts(riid, 16);
    if g == IID_IUNKNOWN || g == IID_IDROPTARGET {
        *ppv = this;
        dt_add_ref(this);
        S_OK
    } else {
        *ppv = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

unsafe extern "system" fn dt_add_ref(this: *mut c_void) -> u32 {
    let t = &*(this as *const DropTarget);
    t.refcount.fetch_add(1, Ordering::Relaxed) as u32 + 1
}

unsafe extern "system" fn dt_release(this: *mut c_void) -> u32 {
    let t = &*(this as *const DropTarget);
    let prev = t.refcount.fetch_sub(1, Ordering::Relaxed);
    // 对象是 Box::leak 出来的单例，计数归零也不释放（窗口销毁时随进程回收）
    prev.saturating_sub(1) as u32
}

unsafe extern "system" fn dt_drag_enter(
    _this: *mut c_void,
    data_obj: *mut c_void,
    _key_state: u32,
    _pt: *const PointL,
    effect: *mut u32,
) -> i32 {
    let ok = extract_dropped_paths(data_obj).is_some();
    let eff = if ok { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
    CURSOR_EFFECT.store(eff, Ordering::Relaxed);
    if !effect.is_null() {
        *effect = eff;
    }
    S_OK
}

unsafe extern "system" fn dt_drag_over(
    _this: *mut c_void,
    _key_state: u32,
    _pt: *const PointL,
    effect: *mut u32,
) -> i32 {
    if !effect.is_null() {
        *effect = CURSOR_EFFECT.load(Ordering::Relaxed);
    }
    S_OK
}

unsafe extern "system" fn dt_drag_leave(_this: *mut c_void) -> i32 {
    CURSOR_EFFECT.store(DROPEFFECT_NONE, Ordering::Relaxed);
    S_OK
}

unsafe extern "system" fn dt_drop(
    _this: *mut c_void,
    data_obj: *mut c_void,
    _key_state: u32,
    _pt: *const PointL,
    effect: *mut u32,
) -> i32 {
    let mut got = false;
    if let Some(paths) = extract_dropped_paths(data_obj) {
        if !paths.is_empty() {
            if let Ok(mut q) = DROPPED.lock() {
                q.extend(paths);
            }
            got = true;
        }
    }
    if !effect.is_null() {
        *effect = if got { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
    }
    S_OK
}

static DROP_TARGET_VTBL: DropTargetVtbl = DropTargetVtbl {
    query_interface: dt_query_interface,
    add_ref: dt_add_ref,
    release: dt_release,
    drag_enter: dt_drag_enter,
    drag_over: dt_drag_over,
    drag_leave: dt_drag_leave,
    drop: dt_drop,
};

/// 原来的窗口过程（子类化前的 WndProc）
static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);
/// 拖放进来、等待主线程取走的文件路径
static DROPPED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// 主窗口收到右键单击抬起（用于弹出自定义菜单；mpv 子窗口已禁用输入，右键会落到主窗口）
static RIGHT_CLICK: AtomicBool = AtomicBool::new(false);

type WndProc = unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize;

unsafe extern "system" fn drop_wndproc(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize {
    if msg == WM_DROPFILES {
        let hdrop = wparam as isize;
        let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
        let mut paths = Vec::new();
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, std::ptr::null_mut(), 0) as usize;
            if len == 0 {
                continue;
            }
            let mut buf: Vec<u16> = vec![0; len + 1];
            let n = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), (len + 1) as u32) as usize;
            if n > 0 {
                buf.truncate(n);
                paths.push(PathBuf::from(String::from_utf16_lossy(&buf)));
            }
        }
        DragFinish(hdrop);
        if let Ok(mut q) = DROPPED.lock() {
            q.extend(paths);
        }
        return 0;
    }

    // winit 窗口类 hbrBackground=0：启动 mpv 阻塞 UI 线程时若收到擦背景消息，
    // 默认擦除会把客户区抹成透明（只剩窗口边框）。这里直接用 Slint 背景色填满兜底。
    if msg == WM_ERASEBKGND {
        let mut rc = Rect::default();
        if GetClientRect(hwnd, &mut rc) != 0 {
            let brush = CreateSolidBrush(0x001A1614); // COLORREF 为 0x00BBGGRR，对应 #14161a
            if brush != 0 {
                FillRect(wparam as isize, &rc, brush);
                DeleteObject(brush);
            }
        }
        return 1;
    }

    // 右键按下/抬起成对吞掉，不让 winit/Slint 看到半次右键（否则右键保持按下态，后续左键手势错乱）
    if msg == WM_RBUTTONDOWN {
        return 0;
    }
    if msg == WM_RBUTTONUP {
        RIGHT_CLICK.store(true, Ordering::SeqCst);
        return 0;
    }

    let orig = ORIG_WNDPROC.load(Ordering::SeqCst);
    if orig == 0 {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    } else {
        CallWindowProcW(orig, hwnd, msg, wparam, lparam)
    }
}

/// 让窗口接受从资源管理器拖进来的文件（只调用一次）
///
/// 关键：winit 0.30 创建窗口时已经用 RegisterDragDrop 注册了它自己的 OLE 拖放目标，
/// 资源管理器拖文件进来走的是 OLE IDropTarget（不会发 WM_DROPFILES），而它产生的
/// `WindowEvent::DroppedFile` 又没被 Slint 后端转发给应用。所以这里先撤销 winit 的
/// 目标，注册我们自己的 IDropTarget，Drop 时直接把 CF_HDROP 路径放进队列。
/// 同时保留 DragAcceptFiles + 子类化作为兜底。
pub fn enable_file_drop(hwnd: Hwnd) {
    unsafe {
        let target = Box::new(DropTarget {
            vtbl: &DROP_TARGET_VTBL,
            refcount: AtomicUsize::new(1),
        });
        let ptr = Box::into_raw(target) as *mut c_void;

        // 撤掉 winit 的 OLE 拖放目标（若未注册会返回错误，忽略）
        RevokeDragDrop(hwnd);
        let hr = RegisterDragDrop(hwnd, ptr);
        if hr < 0 {
            // 注册失败（例如线程 OLE 未初始化）：释放对象，退回 WM_DROPFILES 机制
            drop(Box::from_raw(ptr as *mut DropTarget));
        }

        DragAcceptFiles(hwnd, 1);
        if ORIG_WNDPROC.load(Ordering::SeqCst) == 0 {
            let proc: WndProc = drop_wndproc;
            let prev = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, proc as usize as isize);
            if prev != 0 {
                ORIG_WNDPROC.store(prev, Ordering::SeqCst);
            }
        }
    }
}

/// 取出（并清空）目前已拖放进来的文件路径
/// 非阻塞取一次右键单击事件，返回相对窗口客户区的物理像素坐标
/// 读取当前鼠标在指定窗口客户区内的坐标（像素）
pub fn client_cursor_pos(hwnd: Hwnd) -> Option<(i32, i32)> {
    let mut pt = Point::default();
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return None;
    }
    if unsafe { ScreenToClient(hwnd, &mut pt) } == 0 {
        return None;
    }
    Some((pt.x, pt.y))
}

pub fn take_right_click(hwnd: Hwnd) -> Option<(i32, i32)> {
    if !RIGHT_CLICK.swap(false, Ordering::SeqCst) {
        return None;
    }
    let mut pt = Point::default();
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return None;
    }
    if unsafe { ScreenToClient(hwnd, &mut pt) } == 0 {
        return None;
    }
    Some((pt.x, pt.y))
}

pub fn take_dropped_files() -> Vec<PathBuf> {
    DROPPED
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default()
}

/// 构造 mpv 子窗口的可见区域：`[0, w) x [0, h)` 减去所有 holes（物理像素矩形）。
/// holes 用于让出控制栏/磁力面板/弹出菜单，子窗口本身尺寸在全屏下保持恒定，避免画面缩放抖动。
unsafe fn build_clip_rgn(w: i32, h: i32, holes: &[(i32, i32, i32, i32)]) -> isize {
    let rgn = CreateRectRgn(0, 0, w.max(0), h.max(0));
    if rgn == 0 {
        return 0;
    }
    for &(mut x0, mut y0, mut x1, mut y1) in holes {
        x0 = x0.clamp(0, w);
        x1 = x1.clamp(0, w);
        y0 = y0.clamp(0, h);
        y1 = y1.clamp(0, h);
        if x1 > x0 && y1 > y0 {
            let hr = CreateRectRgn(x0, y0, x1, y1);
            if hr != 0 {
                CombineRgn(rgn, rgn, hr, 4); // 4 = RGN_DIFF
                DeleteObject(hr);
            }
        }
    }
    rgn
}

/// 给 mpv 子窗口设置可见区域：整个 `[0, w) x [0, h)`，再挖掉 holes 指定的物理像素矩形。
pub fn set_window_clip(hwnd: Hwnd, w: i32, h: i32, holes: &[(i32, i32, i32, i32)]) {
    unsafe {
        let rgn = build_clip_rgn(w, h, holes);
        if rgn == 0 {
            return;
        }
        if SetWindowRgn(hwnd, rgn, 1) == 0 {
            // SetWindowRgn 成功时接管区域句柄；失败时才需要自己释放
            DeleteObject(rgn);
        }
    }
}

/// 校验子窗口当前可见区域是否精确等于 `[0, w) x [0, h)` 减去 holes 的结果。
/// 用于发现外部（mpv/驱动）悄悄重置 SetWindowRgn 的情况并自愈，同时避免无变化时重复 SetWindowRgn 引起闪烁。
pub fn window_rgn_matches(hwnd: Hwnd, w: i32, h: i32, holes: &[(i32, i32, i32, i32)]) -> bool {
    unsafe {
        let expected = build_clip_rgn(w, h, holes);
        if expected == 0 {
            return true;
        }
        let actual = CreateRectRgn(0, 0, 0, 0);
        if actual == 0 {
            DeleteObject(expected);
            return true;
        }
        let ok = if GetWindowRgn(hwnd, actual) > 0 {
            let diff = CreateRectRgn(0, 0, 0, 0);
            let same = if diff != 0 {
                // RGN_XOR 为空（NULLREGION=1）说明两个区域完全一致
                CombineRgn(diff, expected, actual, 3) == 1
            } else {
                false
            };
            if diff != 0 {
                DeleteObject(diff);
            }
            same
        } else {
            false
        };
        DeleteObject(actual);
        DeleteObject(expected);
        ok
    }
}
