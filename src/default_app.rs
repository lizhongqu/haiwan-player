//! 注册 / 取消注册为 Windows「默认应用」候选（只写 HKCU，无需管理员权限）。
//!
//! 原则：
//! - 只写我们自己的 ProgID `HaiwanPlayer.Video`、`RegisteredApplications`、Capabilities
//!   以及各扩展名 `OpenWithProgids` 下属于我们的值；
//! - 绝不修改 `Explorer\FileExts\...\UserChoice`（Windows 8+ 有哈希保护，第三方强改会被系统重置并弹提示）。
//!   Windows 10/11 要求最终默认关联必须由用户在系统「默认应用」页确认，因此 `enable` 后由菜单层调起该页。

#[cfg(test)]
use std::path::PathBuf;

pub const PROG_ID: &str = "HaiwanPlayer.Video";
const APP_REG_NAME: &str = "HaiwanPlayer";
const APP_DISPLAY_NAME: &str = "海湾播放器";
const PROG_FRIENDLY_NAME: &str = "海湾播放器视频";
const CAPABILITIES_KEY: &str = "Software\\HaiwanPlayer\\Capabilities";
const CAPABILITIES_ROOT: &str = "Software\\HaiwanPlayer";
const REGISTERED_APPS_KEY: &str = "Software\\RegisteredApplications";
const APP_CLASSES_KEY: &str = "Software\\Classes\\Applications\\haiwan-player.exe";

/// 声明支持的视频扩展名（覆盖主流本地/网络视频容器与流切片）
pub const SUPPORTED_EXTENSIONS: [&str; 18] = [
    ".mp4", ".mkv", ".avi", ".mov", ".flv", ".wmv", ".webm", ".m4v", ".ts",
    ".m2ts", ".mts", ".mpg", ".mpeg", ".rmvb", ".3gp", ".vob", ".asf", ".ogv",
];

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;

    type Hkey = isize;
    type Lstatus = i32;

    const HKEY_CURRENT_USER: Hkey = 0x80000001usize as isize;
    const KEY_QUERY_VALUE: u32 = 0x0001;
    const KEY_SET_VALUE: u32 = 0x0002;
    const KEY_ENUMERATE_SUB_KEYS: u32 = 0x0008;
    const KEY_WRITE: u32 = 0x20006;
    const KEY_READ: u32 = 0x20019;
    const DELETE: u32 = 0x00010000;
    const REG_SZ: u32 = 1;
    const ERROR_SUCCESS: Lstatus = 0;
    const SW_SHOWNORMAL: i32 = 1;
    const SHCNE_ASSOCCHANGED: i32 = 0x08000000;
    const SHCNF_IDLIST: u32 = 0;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            hkey: Hkey,
            sub_key: *const u16,
            reserved: u32,
            class: *mut u16,
            options: u32,
            sam_desired: u32,
            security_attributes: *mut c_void,
            result: *mut Hkey,
            disposition: *mut u32,
        ) -> Lstatus;
        fn RegOpenKeyExW(
            hkey: Hkey,
            sub_key: *const u16,
            options: u32,
            sam_desired: u32,
            result: *mut Hkey,
        ) -> Lstatus;
        fn RegCloseKey(hkey: Hkey) -> Lstatus;
        fn RegSetValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: u32,
            ty: u32,
            data: *const u8,
            cb_data: u32,
        ) -> Lstatus;
        fn RegQueryValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: *mut u32,
            ty: *mut u32,
            data: *mut u8,
            cb_data: *mut u32,
        ) -> Lstatus;
        fn RegDeleteValueW(hkey: Hkey, value_name: *const u16) -> Lstatus;
        fn RegDeleteTreeW(hkey: Hkey, sub_key: *const u16) -> Lstatus;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHChangeNotify(event_id: i32, flags: u32, item1: *const c_void, item2: *const c_void);
        fn ShellExecuteW(
            hwnd: isize,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show_cmd: i32,
        ) -> isize;
    }

    pub(crate) struct KeyGuard(pub(crate) Hkey);
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            if self.0 != 0 {
                unsafe { RegCloseKey(self.0) };
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn create_key(path: &str, access: u32) -> Result<KeyGuard, i32> {
        let w = wide(path);
        let mut h: Hkey = 0;
        let r = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                w.as_ptr(),
                0,
                std::ptr::null_mut(),
                0,
                access,
                std::ptr::null_mut(),
                &mut h,
                std::ptr::null_mut(),
            )
        };
        if r == ERROR_SUCCESS {
            Ok(KeyGuard(h))
        } else {
            Err(r)
        }
    }

    pub(crate) fn open_key(path: &str, access: u32) -> Result<KeyGuard, i32> {
        let w = wide(path);
        let mut h: Hkey = 0;
        let r = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, w.as_ptr(), 0, access, &mut h) };
        if r == ERROR_SUCCESS {
            Ok(KeyGuard(h))
        } else {
            Err(r)
        }
    }

    fn set_sz(hkey: Hkey, name: Option<&str>, val: &str) -> Result<(), i32> {
        let wname = name.map(wide);
        let name_ptr = wname.as_ref().map(|v| v.as_ptr()).unwrap_or(std::ptr::null());
        let wval = wide(val);
        let r = unsafe {
            RegSetValueExW(
                hkey,
                name_ptr,
                0,
                REG_SZ,
                wval.as_ptr() as *const u8,
                (wval.len() * 2) as u32,
            )
        };
        if r == ERROR_SUCCESS { Ok(()) } else { Err(r) }
    }

    pub(crate) fn get_sz(hkey: Hkey, name: Option<&str>) -> Option<String> {
        let wname = name.map(wide);
        let name_ptr = wname.as_ref().map(|v| v.as_ptr()).unwrap_or(std::ptr::null());
        let mut cb: u32 = 0;
        let r = unsafe {
            RegQueryValueExW(hkey, name_ptr, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), &mut cb)
        };
        if r != ERROR_SUCCESS || cb == 0 || cb > 65536 {
            return None;
        }
        let mut buf = vec![0u16; (cb / 2) as usize + 1];
        let r2 = unsafe {
            RegQueryValueExW(
                hkey,
                name_ptr,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut u8,
                &mut cb,
            )
        };
        if r2 != ERROR_SUCCESS {
            return None;
        }
        let units: Vec<u16> = buf
            .into_iter()
            .take_while(|u| *u != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    }

    fn delete_value(path: &str, name: &str) {
        if let Ok(k) = open_key(path, KEY_SET_VALUE) {
            let wn = wide(name);
            unsafe { RegDeleteValueW(k.0, wn.as_ptr()) };
        }
    }

    fn delete_tree(path: &str) {
        if let Some((parent, leaf)) = path.rsplit_once('\\') {
            let access = KEY_READ | DELETE | KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE;
            if let Ok(pk) = open_key(parent, access) {
                let wl = wide(leaf);
                unsafe { RegDeleteTreeW(pk.0, wl.as_ptr()) };
            }
        }
    }

    fn notify_shell() {
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, std::ptr::null(), std::ptr::null()) };
    }

    pub fn exe_command_line() -> Result<(String, String), String> {
        let exe = std::env::current_exe().map_err(|e| format!("获取程序路径失败：{e}"))?;
        let s = exe.to_string_lossy().replace('/', "\\");
        let clean = s.strip_prefix("\\\\?\\").unwrap_or(&s).to_string();
        let icon = format!("\"{clean}\",0");
        let cmd = format!("\"{clean}\" \"%1\"");
        Ok((icon, cmd))
    }

    /// 生成所有要写入的注册表项（纯数据，便于测试与审查）
    fn build_entries(icon: &str, cmd: &str) -> Vec<(String, Option<String>, String)> {
        let mut out = Vec::new();
        // Capabilities：让系统「默认应用」列表识别并显示应用名/图标
        out.push((CAPABILITIES_KEY.into(), Some("ApplicationName".into()), APP_DISPLAY_NAME.into()));
        out.push((
            CAPABILITIES_KEY.into(),
            Some("ApplicationDescription".into()),
            "基于 libmpv 的绿色便携视频播放器".into(),
        ));
        out.push((CAPABILITIES_KEY.into(), Some("ApplicationIcon".into()), icon.into()));
        for ext in SUPPORTED_EXTENSIONS {
            out.push((
                format!("{CAPABILITIES_KEY}\\FileAssociations"),
                Some(ext.to_string()),
                PROG_ID.to_string(),
            ));
        }
        out.push((REGISTERED_APPS_KEY.into(), Some(APP_REG_NAME.into()), CAPABILITIES_KEY.into()));

        // ProgID：双击命令、图标与显示名
        let progid_key = format!("Software\\Classes\\{PROG_ID}");
        out.push((progid_key.clone(), None, PROG_FRIENDLY_NAME.into()));
        out.push((progid_key.clone(), Some("FriendlyAppName".into()), APP_DISPLAY_NAME.into()));
        out.push((progid_key.clone(), Some("DefaultIcon".into()), icon.into()));
        out.push((format!("{progid_key}\\shell\\open\\command"), None, cmd.into()));

        // Applications\haiwan-player.exe：兼容系统按 exe 路径展示与打开方式对话框
        out.push((APP_CLASSES_KEY.into(), None, APP_DISPLAY_NAME.into()));
        out.push((APP_CLASSES_KEY.into(), Some("FriendlyAppName".into()), APP_DISPLAY_NAME.into()));
        out.push((APP_CLASSES_KEY.into(), Some("DefaultIcon".into()), icon.into()));
        out.push((format!("{APP_CLASSES_KEY}\\shell\\open\\command"), None, cmd.into()));
        for ext in SUPPORTED_EXTENSIONS {
            out.push((format!("{APP_CLASSES_KEY}\\SupportedTypes"), Some(ext.to_string()), String::new()));
        }

        // 各扩展名 OpenWithProgids：让右键「打开方式」列表立即出现海湾播放器
        for ext in SUPPORTED_EXTENSIONS {
            out.push((
                format!("Software\\Classes\\{ext}\\OpenWithProgids"),
                Some(PROG_ID.to_string()),
                String::new(),
            ));
        }
        out
    }

    pub fn is_registered() -> bool {
        let Ok(k) = open_key(REGISTERED_APPS_KEY, KEY_QUERY_VALUE) else { return false };
        get_sz(k.0, Some(APP_REG_NAME)).map(|v| v.contains("Capabilities")).unwrap_or(false)
    }

    pub fn enable() -> Result<(), String> {
        let (icon, cmd) = exe_command_line()?;
        for (path, name, val) in build_entries(&icon, &cmd) {
            let k = create_key(&path, KEY_WRITE | KEY_READ)
                .map_err(|e| format!("写入注册表项 {path} 失败（错误码 {e}）"))?;
            set_sz(k.0, name.as_deref(), &val)
                .map_err(|e| format!("写入注册表值 {path} 失败（错误码 {e}）"))?;
        }
        notify_shell();
        Ok(())
    }

    pub fn disable() -> Result<(), String> {
        // 1. 删除各扩展名 OpenWithProgids 下属于我们的值（不动其它播放器、不动默认关联）
        for ext in SUPPORTED_EXTENSIONS {
            delete_value(&format!("Software\\Classes\\{ext}\\OpenWithProgids"), PROG_ID);
        }
        // 2. 删除 Applications\haiwan-player.exe（仅当 command 确实指向播放器，避免误删同名外部项）
        let app_cmd_key = format!("{APP_CLASSES_KEY}\\shell\\open\\command");
        let owned = open_key(&app_cmd_key, KEY_QUERY_VALUE)
            .ok()
            .and_then(|k| get_sz(k.0, None))
            .map(|c| { let l = c.to_ascii_lowercase(); (l.contains("haiwan-player") || l.contains("haiwan_player")) && l.contains("%1") })
            .unwrap_or(false);
        if owned {
            delete_tree(APP_CLASSES_KEY);
        }

        // 3. 删除我们自己的 ProgID 整棵树
        delete_tree(&format!("Software\\Classes\\{PROG_ID}"));

        // 4. 删除 Capabilities 与 RegisteredApplications 登记项
        if let Ok(k) = open_key(CAPABILITIES_KEY, KEY_QUERY_VALUE) {
            let name_ok = get_sz(k.0, Some("ApplicationName"))
                .map(|n| n == APP_DISPLAY_NAME)
                .unwrap_or(false);
            drop(k);
            if name_ok {
                delete_tree(CAPABILITIES_KEY);
                // 尝试删除空的 Software\HaiwanPlayer 父键（有子键时 RegDeleteTreeW 会连同已清空的子树删除）
                delete_tree(CAPABILITIES_ROOT);
            }
        }
        delete_value(REGISTERED_APPS_KEY, APP_REG_NAME);
        notify_shell();
        Ok(())
    }

    /// 打开 Windows 系统「默认应用」设置页，供用户一键确认设为默认
    pub fn open_system_default_apps() -> Result<(), String> {
        let verb = wide("open");
        let uri = wide("ms-settings:defaultapps");
        let r = unsafe {
            ShellExecuteW(0, verb.as_ptr(), uri.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL)
        };
        if r <= 32 {
            Err(format!("打开系统默认应用设置失败（返回码 {r}）"))
        } else {
            Ok(())
        }
    }

    /// 当前默认打开 .mp4 的 ProgId（仅查询，用于提示展示）
    pub fn current_mp4_default_progid() -> Option<String> {
        let k = open_key(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.mp4\\UserChoice",
            KEY_QUERY_VALUE,
        ).ok()?;
        get_sz(k.0, Some("ProgId"))
    }
}

#[cfg(windows)]
pub use imp::{current_mp4_default_progid, disable, enable, is_registered, open_system_default_apps};

/// 供非 Windows 平台编译占位（项目仅面向 Windows）
#[cfg(not(windows))]
pub fn is_registered() -> bool { false }

/// 双击命令行拼接逻辑（跨平台纯函数，供单元测试验证引号与参数占位）
#[cfg(test)]
pub fn format_open_command(exe_path: &str) -> String {
    let clean = exe_path.replace('/', "\\");
    let clean = clean.strip_prefix("\\\\?\\").unwrap_or(&clean);
    format!("\"{clean}\" \"%1\"")
}

#[cfg(test)]
pub fn command_for_current_exe() -> Option<String> {
    std::env::current_exe()
        .ok()
        .map(|p: PathBuf| format_open_command(&p.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_command_handles_spaces_and_forward_slashes() {
        let c = format_open_command("C:/Program Files/Haiwan Player/haiwan-player.exe");
        assert_eq!(c, "\"C:\\Program Files\\Haiwan Player\\haiwan-player.exe\" \"%1\"");
        let verbatim = format_open_command("\\\\?\\D:\\tools\\haiwan-player.exe");
        assert_eq!(verbatim, "\"D:\\tools\\haiwan-player.exe\" \"%1\"");
    }

    #[test]
    fn extensions_are_valid_and_unique() {
        assert!(SUPPORTED_EXTENSIONS.len() >= 12);
        for e in SUPPORTED_EXTENSIONS {
            assert!(e.starts_with('.') && e.len() >= 3);
            assert!(e.chars().skip(1).all(|ch| ch.is_ascii_alphanumeric()));
        }
        for (i, a) in SUPPORTED_EXTENSIONS.iter().enumerate() {
            for b in &SUPPORTED_EXTENSIONS[i + 1..] {
                assert_ne!(a, b, "扩展名重复: {a}");
            }
        }
        assert!(SUPPORTED_EXTENSIONS.contains(&".mp4"));
        assert!(SUPPORTED_EXTENSIONS.contains(&".mkv"));
    }

    #[test]
    fn command_for_current_exe_ends_with_placeholder() {
        if let Some(c) = command_for_current_exe() {
            assert!(c.ends_with("\" \"%1\""));
        }
    }

    /// 真实注册表往返测试（只写/删本程序专属 HKCU 键与 OpenWithProgids 子值，不改 UserChoice）。
    /// 手动运行：cargo test --release default_app_roundtrip_real_registry -- --ignored
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn default_app_roundtrip_real_registry() {
        // 测试前先确保干净起点（同时清理历史失败运行可能留下的残留）
        disable().expect("pre-clean failed");
        assert!(!is_registered(), "清理后仍显示已注册");

        enable().expect("enable failed");
        assert!(is_registered(), "enable 后 is_registered() 应为 true");

        // 直接用 Win32 API 校验键值（不启动 reg.exe 等外部进程）
        {
            let ck = imp::open_key(&format!("Software\\Classes\\{PROG_ID}\\shell\\open\\command"), 0x20019)
                .expect("ProgID command 键不存在");
            let cmd = imp::get_sz(ck.0, None).expect("ProgID command 默认值不存在");
            assert!(cmd.to_ascii_lowercase().contains("haiwan") && cmd.contains("%1"), "command 内容异常: {cmd}");

            let ow = imp::open_key("Software\\Classes\\.mp4\\OpenWithProgids", 0x20019)
                .expect(".mp4 OpenWithProgids 不存在");
            assert!(imp::get_sz(ow.0, Some(PROG_ID)).is_some(), "OpenWithProgids 未写入");

            let fa = imp::open_key(&format!("{CAPABILITIES_KEY}\\FileAssociations"), 0x20019)
                .expect("Capabilities FileAssociations 不存在");
            assert_eq!(imp::get_sz(fa.0, Some(".mkv")).as_deref(), Some(PROG_ID));
        }

        disable().expect("disable failed");
        assert!(!is_registered(), "disable 后 is_registered() 应为 false");

        assert!(imp::open_key(&format!("Software\\Classes\\{PROG_ID}"), 0x20019).is_err(), "ProgID 键未删净");
        assert!(imp::open_key(CAPABILITIES_ROOT, 0x20019).is_err(), "Capabilities 根键未删净");
        assert!(imp::open_key(APP_CLASSES_KEY, 0x20019).is_err(), "Applications 键未删净");
        if let Ok(ow) = imp::open_key("Software\\Classes\\.mp4\\OpenWithProgids", 0x20019) {
            assert!(imp::get_sz(ow.0, Some(PROG_ID)).is_none(), "OpenWithProgids 残留值未删净");
        }
    }
}
