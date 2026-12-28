//! libmpv 的最小安全封装。
//!
//! 直接通过 `libloading` 在运行时加载 `libmpv-2.dll` 并调用 C 接口，
//! 避免 bindgen / libclang / 导入库等编译期依赖。

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};

use libloading::Library;

const MPV_FORMAT_DOUBLE: c_int = 5;

#[repr(C)]
struct MpvHandle {
    _private: [u8; 0],
}

type FnCreate = unsafe extern "C" fn() -> *mut MpvHandle;
type FnSetOptionString =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int;
type FnSetProperty =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type FnSetPropertyString =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int;
type FnGetProperty =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type FnGetPropertyString = unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> *mut c_char;
type FnFree = unsafe extern "C" fn(*mut c_void);
type FnCommand = unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int;
type FnInitialize = unsafe extern "C" fn(*mut MpvHandle) -> c_int;
type FnTerminateDestroy = unsafe extern "C" fn(*mut MpvHandle);
type FnErrorString = unsafe extern "C" fn(c_int) -> *const c_char;

pub struct Mpv {
    _lib: Library,
    ctx: *mut MpvHandle,
    set_option_string: FnSetOptionString,
    set_property: FnSetProperty,
    set_property_string: FnSetPropertyString,
    get_property: FnGetProperty,
    get_property_string: FnGetPropertyString,
    mpv_free: FnFree,
    command: FnCommand,
    terminate_destroy: FnTerminateDestroy,
    error_string: FnErrorString,
}

unsafe fn load_sym<T: Copy>(lib: &Library, name: &[u8]) -> Result<T, String> {
    let sym: libloading::Symbol<T> = lib.get(name).map_err(|e| {
        format!(
            "找不到符号 {}：{e}",
            String::from_utf8_lossy(&name[..name.len() - 1])
        )
    })?;
    Ok(*sym)
}

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: isize, flags: u32) -> isize;
}

/// 启动时在后台线程预加载 libmpv-2.dll（100+ MB，冷加载实测约 1.3s），
/// 让磁盘读取、重定位和静态初始化与窗口首帧渲染并行完成。
/// 句柄在进程生命周期内保持不释放；随后 Mpv::new 里的 Library::new 命中已加载模块即刻返回。
pub fn preload_library_async() {
    let _ = std::thread::Builder::new()
        .name("mpv-dll-preload".to_string())
        .spawn(|| {
            let mut candidates: Vec<PathBuf> = Vec::new();
            if let Ok(exe) = std::env::current_exe() {
                if let Some(dir) = exe.parent() {
                    candidates.push(dir.join("libmpv-2.dll"));
                    candidates.push(dir.join("lib").join("libmpv-2.dll"));
                }
            }
            const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x0000_0008;
            for path in &candidates {
                if path.is_file() {
                    let w: Vec<u16> = path.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
                    if unsafe { LoadLibraryExW(w.as_ptr(), 0, LOAD_WITH_ALTERED_SEARCH_PATH) } != 0 {
                        return;
                    }
                }
            }
            let w: Vec<u16> = "libmpv-2.dll".encode_utf16().chain(std::iter::once(0)).collect();
            unsafe { LoadLibraryExW(w.as_ptr(), 0, 0) };
        });
}

fn load_library() -> Result<Library, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    // 1) exe 同目录（绿色发布与 cargo target 目录的标准位置，build.rs 会确保开发构建也已就位）
    // 2) exe 同级 lib 子目录（可选组织方式）
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("libmpv-2.dll"));
            candidates.push(dir.join("lib").join("libmpv-2.dll"));
        }
    }

    let mut load_errors: Vec<String> = Vec::new();
    for path in &candidates {
        if path.is_file() {
            match unsafe { Library::new(path) } {
                Ok(lib) => return Ok(lib),
                Err(e) => load_errors.push(format!("{}：{e}", path.display())),
            }
        }
    }
    // 3) 裸文件名交给系统加载器按 PATH 等规则搜索（不预先做当前目录 exists 判断）
    match unsafe { Library::new("libmpv-2.dll") } {
        Ok(lib) => Ok(lib),
        Err(e) => {
            load_errors.push(format!("系统 PATH 搜索：{e}"));
            Err(format!(
                "找不到可用的 libmpv-2.dll，请把它放在 haiwan-player.exe 同目录。详情：{}",
                load_errors.join("；")
            ))
        }
    }
}

impl Mpv {
    /// 创建并初始化 mpv 实例，`wid` 为要嵌入的父窗口句柄（HWND）。
    pub fn new(wid: isize) -> Result<Mpv, String> {
        let lib = load_library()?;
        unsafe {
            let create: FnCreate = load_sym(&lib, b"mpv_create\0")?;
            let set_option_string: FnSetOptionString = load_sym(&lib, b"mpv_set_option_string\0")?;
            let set_property: FnSetProperty = load_sym(&lib, b"mpv_set_property\0")?;
            let set_property_string: FnSetPropertyString =
                load_sym(&lib, b"mpv_set_property_string\0")?;
            let get_property: FnGetProperty = load_sym(&lib, b"mpv_get_property\0")?;
            let get_property_string: FnGetPropertyString =
                load_sym(&lib, b"mpv_get_property_string\0")?;
            let mpv_free: FnFree = load_sym(&lib, b"mpv_free\0")?;
            let command: FnCommand = load_sym(&lib, b"mpv_command\0")?;
            let initialize: FnInitialize = load_sym(&lib, b"mpv_initialize\0")?;
            let terminate_destroy: FnTerminateDestroy =
                load_sym(&lib, b"mpv_terminate_destroy\0")?;
            let error_string: FnErrorString = load_sym(&lib, b"mpv_error_string\0")?;

            let ctx = create();
            if ctx.is_null() {
                return Err("mpv_create 返回空指针".into());
            }

            // 构造 Mpv 后即使后续失败，也会由 Drop 负责销毁 ctx
            let mpv = Mpv {
                _lib: lib,
                ctx,
                set_option_string,
                set_property,
                set_property_string,
                get_property,
                get_property_string,
                mpv_free,
                command,
                terminate_destroy,
                error_string,
            };

            mpv.set_option("wid", &wid.to_string())?;
            mpv.set_option("hwdec", "auto-safe")?; // 显卡硬解
            mpv.set_option("keep-open", "yes")?; // 播完停在最后一帧
            mpv.set_option("osc", "no")?; // 关闭 mpv 自带界面
            mpv.set_option("input-default-bindings", "no")?;
            mpv.set_option("input-vo-keyboard", "no")?;
            // 禁止 mpv 自行处理拖入文件，统一由我们的 DropTarget 进播放列表队列
            mpv.set_option("input-builtin-drag-and-drop", "no")?;
            mpv.set_option("drag-and-drop", "no")?;
            // 嵌入模式下严禁 mpv 自行改父窗口尺寸/自动适配缩放：mpv 默认 autofit=60%
            // 和 auto-window-resize 会在自己的渲染线程里 SetWindowPos 拉大主窗口，
            // 主线程未跟上重绘时整块客户区（含底栏）会被显示成透明边框。
            mpv.set_option("autofit", "0")?;
            mpv.set_option("autofit-smaller", "0%")?;
            mpv.set_option("autofit-larger", "0%")?;
            mpv.set_option("auto-window-resize", "no")?;
            mpv.set_option("snap-window", "no")?;
            mpv.set_option("volume", "80")?;
            mpv.set_option("osd-font", "Microsoft YaHei")?;
            mpv.set_option("osd-font-size", "42")?;
            mpv.set_option("sub-auto", "fuzzy")?; // 自动加载同名外挂字幕
            mpv.set_option("sub-font", "Microsoft YaHei")?; // 中文字幕缺字体时避免豆腐块
            // 缓存 / 预读：本地文件也启用缓存并加大预读量，跳转后少等磁盘读取，减轻卡顿
            mpv.set_option("cache", "yes")?;
            mpv.set_option("demuxer-max-bytes", "256MiB")?;
            mpv.set_option("demuxer-max-back-bytes", "64MiB")?;
            mpv.set_option("demuxer-readahead-secs", "30")?;
            mpv.set_option("network-timeout", "120")?; // 磁力流慢时别因几秒收不到数据就中断
            mpv.set_option("screenshot-format", "png")?; // 截图默认保存 PNG

            let r = (initialize)(mpv.ctx);
            if r < 0 {
                return Err(format!("mpv_initialize 失败：{}", mpv.err(r)));
            }
            Ok(mpv)
        }
    }

    fn err(&self, code: c_int) -> String {
        unsafe {
            let p = (self.error_string)(code);
            if p.is_null() {
                format!("错误码 {code}")
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }

    fn set_option(&self, name: &str, value: &str) -> Result<(), String> {
        let n = CString::new(name).map_err(|_| "选项名含空字符".to_string())?;
        let v = CString::new(value).map_err(|_| "选项值含空字符".to_string())?;
        let r = unsafe { (self.set_option_string)(self.ctx, n.as_ptr(), v.as_ptr()) };
        if r < 0 {
            Err(format!("设置选项 {name}={value} 失败：{}", self.err(r)))
        } else {
            Ok(())
        }
    }

    fn command_str(&self, args: &[&str]) -> Result<(), String> {
        let cs: Vec<CString> = args
            .iter()
            .map(|a| CString::new(*a).unwrap_or_else(|_| CString::new("").unwrap()))
            .collect();
        let mut ptrs: Vec<*const c_char> = cs.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        let r = unsafe { (self.command)(self.ctx, ptrs.as_ptr()) };
        if r < 0 {
            Err(format!(
                "命令 {} 失败：{}",
                args.first().unwrap_or(&""),
                self.err(r)
            ))
        } else {
            Ok(())
        }
    }

    fn set_flag(&self, name: &str, value: bool) -> Result<(), String> {
        let n = CString::new(name).map_err(|_| "属性名含空字符".to_string())?;
        let v = CString::new(if value { "yes" } else { "no" }).unwrap();
        let r = unsafe { (self.set_property_string)(self.ctx, n.as_ptr(), v.as_ptr()) };
        if r < 0 {
            Err(format!("设置属性 {name} 失败：{}", self.err(r)))
        } else {
            Ok(())
        }
    }

    fn get_flag(&self, name: &str) -> Option<bool> {
        // 用字符串接口读取 flag 属性（返回 "yes"/"no"）：
        // 不受 mpv_get_property 的 FLAG/INT64 二进制宽度差异影响
        match self.get_string(name)?.as_str() {
            "yes" | "true" | "1" => Some(true),
            "no" | "false" | "0" => Some(false),
            _ => None,
        }
    }

    fn set_f64(&self, name: &str, value: f64) -> Result<(), String> {
        let n = CString::new(name).map_err(|_| "属性名含空字符".to_string())?;
        let mut v = value;
        let r = unsafe {
            (self.set_property)(
                self.ctx,
                n.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut v as *mut f64 as *mut c_void,
            )
        };
        if r < 0 {
            Err(format!("设置属性 {name} 失败：{}", self.err(r)))
        } else {
            Ok(())
        }
    }

    fn get_f64(&self, name: &str) -> Option<f64> {
        let n = CString::new(name).ok()?;
        let mut v: f64 = 0.0;
        let r = unsafe {
            (self.get_property)(
                self.ctx,
                n.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut v as *mut f64 as *mut c_void,
            )
        };
        if r >= 0 {
            Some(v)
        } else {
            None
        }
    }

    fn get_string(&self, name: &str) -> Option<String> {
        let n = CString::new(name).ok()?;
        let p = unsafe { (self.get_property_string)(self.ctx, n.as_ptr()) };
        if p.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(p).to_string_lossy().into_owned() };
        unsafe { (self.mpv_free)(p as *mut c_void) };
        Some(s)
    }

    // ---------- 对外的高层操作 ----------

    pub fn load_file(&self, path: &Path) -> Result<(), String> {
        let p = path
            .to_str()
            .ok_or_else(|| "文件路径包含无法识别的字符".to_string())?;
        self.command_str(&["loadfile", p, "replace"])
    }

    /// 加载 URL（http/https 等），用于磁力链接的本地流服务地址
    pub fn load_url(&self, url: &str) -> Result<(), String> {
        self.command_str(&["loadfile", url, "replace"])
    }

    /// 停止播放并清空当前文件
    pub fn stop(&self) -> Result<(), String> {
        self.command_str(&["stop"])
    }

    pub fn seek_absolute(&self, seconds: f64) -> Result<(), String> {
        let t = format!("{:.3}", seconds.max(0.0));
        self.command_str(&["seek", &t, "absolute"])
    }

    pub fn seek_relative(&self, delta: f64) -> Result<(), String> {
        let t = format!("{:.3}", delta);
        self.command_str(&["seek", &t, "relative"])
    }

    pub fn set_pause(&self, paused: bool) -> Result<(), String> {
        self.set_flag("pause", paused)
    }

    pub fn pause(&self) -> Option<bool> {
        self.get_flag("pause")
    }

    pub fn eof_reached(&self) -> bool {
        self.get_flag("eof-reached").unwrap_or(false)
    }

    pub fn duration(&self) -> Option<f64> {
        self.get_f64("duration")
    }

    pub fn time_pos(&self) -> Option<f64> {
        self.get_f64("time-pos")
    }

    pub fn set_volume(&self, v: f64) -> Result<(), String> {
        self.set_f64("volume", v.clamp(0.0, 130.0))
    }

    pub fn volume(&self) -> Option<f64> {
        self.get_f64("volume")
    }

    pub fn set_mute(&self, muted: bool) -> Result<(), String> {
        self.set_flag("mute", muted)
    }

    pub fn mute(&self) -> Option<bool> {
        self.get_flag("mute")
    }

    pub fn set_speed(&self, v: f64) -> Result<(), String> {
        self.set_f64("speed", v.clamp(0.1, 8.0))
    }

    pub fn speed(&self) -> Option<f64> {
        self.get_f64("speed")
    }

    pub fn media_title(&self) -> Option<String> {
        self.get_string("media-title")
    }

    /// 执行 mpv 命令（参数数组形式，路径带空格/中文都不需要手动转义）
    pub fn cmd(&self, args: &[&str]) -> Result<(), String> {
        self.command_str(args)
    }

    /// 读取字符串属性（track-list/count、sid 等都能读；不存在返回 None）
    pub fn prop_str(&self, name: &str) -> Option<String> {
        self.get_string(name)
    }

    /// 读取浮点属性（非有限值视为无效）
    pub fn prop_f64(&self, name: &str) -> Option<f64> {
        self.get_string(name)?
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
    }

    /// 读取整型属性（四舍五入）
    pub fn prop_i64(&self, name: &str) -> Option<i64> {
        self.prop_f64(name).map(|v| v.round() as i64)
    }

    /// 读取布尔属性（yes/true/1 为 true）
    pub fn prop_bool(&self, name: &str) -> Option<bool> {
        match self.get_string(name)?.trim() {
            "yes" | "true" | "1" => Some(true),
            "no" | "false" | "0" => Some(false),
            _ => None,
        }
    }

    /// 写字符串属性（如 sid=数字/no、sub-add 等）
    pub fn set_prop_str(&self, name: &str, value: &str) -> Result<(), String> {
        let n = CString::new(name).map_err(|_| "属性名含空字符".to_string())?;
        let v = CString::new(value).map_err(|_| "属性值含空字符".to_string())?;
        let r = unsafe { (self.set_property_string)(self.ctx, n.as_ptr(), v.as_ptr()) };
        if r < 0 {
            Err(format!("设置属性 {name}={value} 失败：{}", self.err(r)))
        } else {
            Ok(())
        }
    }

    /// 截图保存为 PNG（带字幕）
    pub fn screenshot_to_file(&self, path: &str) -> Result<(), String> {
        self.command_str(&["screenshot-to-file", path, "subtitles"])
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        unsafe { (self.terminate_destroy)(self.ctx) };
    }
}
