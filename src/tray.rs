//! 系统托盘图标（独立根组件）：仅在磁力下载任务后台驻留时显示。
//! 左键单击图标或点菜单「打开海湾播放器」唤醒隐藏窗口；提供暂停/继续下载与彻底退出后台。

mod imp {
    slint::slint! {
        #[edition = "1.19"]
        export component TrayIcon inherits SystemTrayIcon {
            in property <string> pause-title: "暂停后台下载";
            in property <string> tray-tooltip: "海湾播放器 - 后台缓存磁力中";
            icon: @image-url("../icons/01-hologram-neon.png");
            tooltip: root.tray-tooltip;
            callback open-window();
            callback toggle-pause();
            callback stop-and-quit();

            clicked => { root.open-window(); }

            Menu {
                MenuItem {
                    title: "打开海湾播放器";
                    activated => { root.open-window(); }
                }
                MenuItem {
                    title: root.pause-title;
                    activated => { root.toggle-pause(); }
                }
                MenuItem {
                    title: "停止下载并退出后台";
                    activated => { root.stop-and-quit(); }
                }
            }
        }
    }
}

pub use imp::TrayIcon;

/// 隐藏托盘图标（图标不可见后不再阻止事件循环退出）
pub fn hide_tray(st: &mut crate::state::PlayerState) {
    if st.tray_visible {
        if let Some(tray) = st.tray.as_ref() {
            let _ = tray.hide();
        }
        st.tray_visible = false;
        st.last_tray_tip.clear();
    }
}
