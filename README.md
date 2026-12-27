# 海湾播放器（Haiwan Player）

[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-blue.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-lightgrey.svg)](#下载与安装)
[![Tech Stack](https://img.shields.io/badge/Rust-libmpv%20%2B%20Slint-orange.svg)](#从源码构建与测试)

基于 **Rust + libmpv + Slint** 的 Windows 本地视频播放器。极简无边框界面、绿色免安装（配置和缓存只放程序目录，不写注册表和 `%APPDATA%`），支持本地播放与磁力链接边下边播。

![海湾播放器运行截图](docs/screenshot.png)

> 截图画面：《Big Buck Bunny: Sunflower version》，Blender Foundation 出品，遵循 [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/) 许可。

## 功能亮点

- **本地播放**：文件对话框多选 / 命令行多文件 / 直接拖进窗口；硬件解码（D3D11VA `hwdec=auto-safe`）；自动加载同目录外挂字幕。
- **极简无边框界面**：自绘标题与底栏，细线进度条 + 唯一蓝色圆形主按钮；全屏 3 秒无操作自动隐藏控制栏与鼠标指针，鼠标一动即恢复。
- **磁力链接边下边播**：粘贴 `magnet:?xt=urn:btih:...` 或 40 位 info-hash 即可解析，自动挑最大的视频文件只下该片，本地 HTTP 流交给 mpv 播放，支持随意拖动进度；停止播放自动清理缓存。使用前请先阅读[磁力功能说明与免责声明](#磁力功能说明与免责声明)。
- **字幕与音轨**：`B` 切音轨、`C` 切字幕/加载外挂字幕；字幕延迟 ±0.1s/0.5s、大小缩放（0.5x~2.5x）、位置上下微调面板连续可调，不会被底栏挡住。
- **播放体验**：倍速（0.5x~4x）、循环模式（列表/单曲/顺序，`R` 切换）、AB 循环（`N`）、画面比例（`A`）、画面旋转与去隔行、亮度/对比度/饱和度调节、截图（`S`）。
- **音频高级设置**：声道模式（立体声/单声道混音/仅左右声道）、音频输出设备选择、S/PDIF 与 HDMI 音频直通（外接功放/回音壁用）、音画同步调节。
- **断点续播与历史**：自动记录播放位置（最多 500 条），下次打开同一文件自动跳回上次进度（5 秒以后、95% 之前）；可一键清除。
- **章节跳转与持久化**：支持内嵌章节列表与 `,`/`.` 前后章节跳转；循环模式、比例、声道、字幕偏移等偏好实时原子落盘，强杀/断电不丢。

<details>
<summary>展开查看完整功能细节</summary>

- 打开方式：文件对话框（可多选追加）/ 命令行参数（可多个）/ 拖放文件进窗口。
- 播放 / 暂停：单击画面或空格；播完停在最后一帧，再按播放从头重播；底部蓝色圆形主按钮随状态切换图标。
- 进度条点击或拖动跳转、后退 / 前进 10 秒。
- 倍速菜单：0.5x / 0.75x / 1x / 1.25x / 1.5x / 2x / 3x / 4x，当前档位高亮。
- 音量滑块 / 方向键步进 / M 键一键静音（调音量自动解除静音）。
- 全屏：`F` / `F11` / 双击画面 / 按钮进入，`Esc` 或按钮退出；全屏保留完整控制栏，播放中 3 秒无操作隐藏，暂停/播完保持显示。
- 播放列表侧栏（240px）：点击切换、`×` 移除、清空、上一首/下一首、播完自动下一首；列表持久化到 `data/playlist.txt`（自动过滤已不存在的文件）。
- 字幕菜单支持关闭字幕与 `sub-add` 加载外挂字幕；字幕延迟、缩放（0.5x~2.5x）、位置偏移分项可调与重置，菜单不关闭可连续微调。
- 声道模式：自动（auto-safe）/ 立体声 / 单声道混音 / 仅左声道 / 仅右声道（基于 mpv `pan` 滤镜，切换即时生效）。
- 音频输出设备：枚举 `audio-device-list`，勾选实时生效并持久化。
- 音频直通：关闭 / S/PDIF（`ac3,eac3,dts`）/ HDMI（`ac3,eac3,dts,dts-hd,truehd`）。开启直通后普通音箱不出声属正常现象，请外接解码功放/回音壁。
- 右键总菜单：画面上右键弹出，支持 `↑`/`↓` 循环选择、`Enter` 执行、`Esc` 按进入层级逐级返回；调节与勾选类操作原地刷新不闪屏、不丢高亮。
- 菜单打开时快捷键：空格仍可暂停/播放，`B`/`C`/`A` 直接切换音轨/字幕/比例菜单，`?` 或 `/` 打开快捷键帮助。

</details>

## 快捷键

| 按键 | 作用 |
|---|---|
| 空格 / 单击画面 | 播放 / 暂停 |
| ← / → | 后退 / 前进 10 秒 |
| ↑ / ↓ | 音量 +5 / -5（菜单打开时用于切换菜单项） |
| M | 一键静音 / 取消静音 |
| F 或 F11 | 切换全屏（Esc 退出全屏） |
| L | 显示 / 隐藏播放列表 |
| PageUp / PageDown | 上一首 / 下一首 |
| O | 打开视频对话框 |
| B | 音轨菜单（切换多音轨视频的音轨） |
| C | 字幕轨菜单（切换 / 关闭字幕 / 加载外挂字幕 / 字幕调整） |
| R | 循环模式切换（顺序播放 → 列表循环 → 单曲循环） |
| A | 画面比例菜单 |
| N | AB 循环（依次：设 A 点 → 设 B 点开启循环 → 清除） |
| , / .（或 `<` / `>`） | 上一章 / 下一章 |
| S | 截图（PNG，带字幕，保存到程序目录 `screenshots\`） |
| 鼠标右键 | 弹出总菜单（`Enter` 执行高亮项，`Esc` 逐级返回或关闭） |
| ? 或 / | 打开快捷键帮助菜单 |

## 下载与安装

普通用户无需安装 Rust、Python 或 mpv：

1. 前往 [GitHub Releases](https://github.com/lizhongqu/haiwan-player/releases) 下载最新版 `haiwan-player-<version>-windows-x86_64.zip`。
2. 解压到任意位置（建议纯英文路径），进入 `haiwan-player/` 文件夹，双击 `haiwan-player.exe` 即可运行（`libmpv-2.dll` 已随附同目录）。
3. 也可以把视频文件直接拖到 `haiwan-player.exe` 图标上打开，或在命令行执行 `haiwan-player.exe a.mp4 b.mp4`。

> **关于 Windows SmartScreen「Windows 已保护你的电脑」蓝色提示：**
> 本项目是个人开源软件，没有购买商业代码签名证书，因此首次运行或刚发布的新版本可能被 SmartScreen 拦截。这是微软对未签名新程序的通用提示，不代表检测到病毒。
> 如果你信任源码，可以点击 **「更多信息」→「仍要运行」**；更稳妥的方式是按下文「从源码构建与测试」自己在本机编译。请只从本仓库 Releases 或自行编译获取安装包，不要用来路不明的第三方重打包版本。

## 绿色便携与数据目录

所有运行时文件默认都在**程序自身所在目录**下，不写注册表，也不向 `%APPDATA%` 写入任何内容：

```text
<exe 所在目录>/
├─ haiwan-player.exe
├─ libmpv-2.dll
├─ data/
│  ├─ settings.txt     循环/声道/比例/字幕/画面调节/侧栏等偏好
│  ├─ playlist.txt     播放列表
│  └─ history.txt      断点续播历史
├─ cache/              磁力下载缓存（程序固定使用此目录，不写其他盘或临时目录）
└─ screenshots/        按 S 保存的截图
```

- 环境变量 `HAIWAN_HOME` 可覆盖便携根目录（相对路径按当前工作目录解析），常用于多实例隔离或自动化测试；**设置 `HAIWAN_HOME` 时不会执行旧配置迁移**。
- 从旧版升级：若未设置 `HAIWAN_HOME`，首次启动会把旧 `%APPDATA%\haiwan-player` 下的 `settings.txt`、`playlist.txt`、`history.txt` **非破坏性复制**（只复制新目录缺失的文件，原文件保留不动）到 `data/`。
- 若把程序放在 U 盘或只读目录且不可写，原子写入会尽力回退并向 stderr 输出错误提示。

## 磁力功能说明与免责声明

- **纯技术工具，不内置任何资源**：海湾播放器只解析用户自行粘贴的磁力链接/info-hash，本身不提供、索引或推荐任何影视资源。
- **版权合规**：请仅下载/播放你有权访问的内容。使用本工具下载、分享受版权保护的内容而产生的法律责任，由使用者自行承担，与开发者无关。
- **P2P 特性（使用前务必了解）**：
  - BT 协议在下载的同时会向其他节点**上传你已下载的数据分片**，会计入上行带宽；镜像限速/流量计费网络请留意。
  - 通过 DHT 与公共 tracker 找种时，你的公网 IP 地址对其他做种节点是**公开可见**的，请知悉隐私影响。
- **速度与可用性取决于网络**：冷门、无做种（0 做种者）或失效的种子可能长时间卡在解析或 0 速度，并非播放器故障。解析超时为 60 秒；起播前缓冲达到约 5%（1~8 MB 门槛）后自动开始播放。
- **磁盘与缓存**：磁力下载缓存在程序目录 `cache/` 下，停止播放、切回本地文件或正常退出时会自动清理。若异常断电导致残留，可手动删除 `cache/` 子目录，不影响程序运行。

## 从源码构建与测试

### 环境前提

- Windows 10/11（64 位）、Python 3。
- 通过 rustup 安装的 **`stable-x86_64-pc-windows-gnu`** 工具链。链接器、汇编器与 `dlltool` 均由 rustup 的 GNU 工具链自带，**不需要安装 Visual Studio，也不需要另装外部 MinGW**。
- **仓库路径（以及 `target` 所在路径）必须为纯英文 ASCII 路径。**

### 构建步骤

1. **获取 `libmpv-2.dll`**（约 116 MiB，超过 GitHub 单文件 100 MiB 上限，故不入 Git 仓库）：

   ```bat
   python scripts/fetch_mpv.py
   ```

   - **默认锁定版本**：脚本默认下载锁定的 `2026-12-26-b7b815eabe` 标准 `mpv-dev-x86_64-...` 包（非 v3 AVX2 包，兼容老 CPU），**强制校验写死的归档 SHA-256**。优先从本仓库固定镜像 Release `deps-mpv-2026-12-26-b7b815eabe` 下载（长期有效），镜像不可用时回退上游 `zhongfly/mpv-winbuild` 锁定 tag（上游只保留约 30 天构建）。
   - 可选参数：`--latest` 改用上游最新发布（仅校验 API digest）、`--force` 强制重下、`--dry-run` 只查看匹配资源与下载地址、`--lgpl` 下载 LGPLv2.1+ 构建（若改用 LGPL 构建并闭源分发，请自行核对全部组件许可与动态链接合规义务；本项目官方 Release 默认使用标准 GPL 构建并整体按 GPL-3.0 开源）。
   - 只提取 `libmpv-2.dll` 到 `lib/`（优先用 7z，否则用 Windows 自带 `tar.exe`）。

2. **一键构建绿色包**（双击 `build.bat` 或执行）：

   ```bat
   python scripts/package.py
   ```

   - 编译 `cargo build --release`，把 `libmpv-2.dll` 复制到 `target/release/`（`build.rs` 也做了这件事，直接 `cargo run --release` 同样能跑）。
   - 输出 `dist/haiwan-player.exe`、`dist/libmpv-2.dll`、`dist/README.txt`、`dist/LICENSE.txt`（GPL-3.0 全文）、`dist/THIRD-PARTY-NOTICES.txt`（第三方许可与源码获取说明），以及可直接上传 GitHub Releases 的 `dist/haiwan-player-<version>-windows-x86_64.zip`（自动 `testzip()` 校验，zip 内顶层为 `haiwan-player/` 目录，上述许可文件均已打入包内）。

3. **单元测试与实机回归**：

   ```bat
   cargo test --release -j 2
   ```

   `tests/e2e_check.py` 需要 Pillow（`python -m pip install pillow`）；若 PATH 中有 `ffmpeg` 会自动合成带音轨样本测试 `B` 音轨菜单，否则跳过音轨断言：

   ```bat
   python tests/e2e_check.py
   ```

   端到端测试把配置与假 `APPDATA` 隔离在 `target/e2e-work/` 下，截图写到 `target/e2e-screenshots/`，强杀与窗口查找只针对自己启动的进程 PID，不影响本机其他播放器实例。

4. **关于「纯英文 ASCII 路径」要求**：

   - 请将仓库放在纯英文路径下（如 `D:\haiwan-player`），不要放在含中文或其他非 ASCII 字符的目录中，也不要把 `CARGO_TARGET_DIR` 指向非 ASCII 路径。
   - 原因：上游 GNU binutils 的 `ld.exe` 与 `dlltool.exe` 在 Windows 下使用窄字符文件 API，无法正确处理中文绝对路径。
   - 本项目直接调用默认工具链；`scripts/package.py` 检测到项目路径含非 ASCII 字符会直接报错提示。

5. **GitHub Actions 自动发布**：

   `.github/workflows/release.yml` 在推送 `v*` tag 时自动完成：安装 GNU 工具链 → `fetch_mpv.py`（默认走固定锁定版本）→ 单元测试 → `package.py` → 上传 zip 到对应 GitHub Release（打 tag 前先确保 `Cargo.toml` 中 `version` 与预期版本一致）。手动触发 workflow 时只上传 Actions artifact，不创建 Release。

### 目录结构

```text
ui/app.slint      界面（Slint 声明式 UI + 键盘快捷键 FocusScope）
src/main.rs       入口与回调接线（bind!/bind1! 宏 + 100ms Timer + 退出清理）
src/state.rs      PlayerState / ClipState 状态定义、常量、光标与控制栏唤出
src/player.rs     播放会话操作（加载/停止/切歌/列表增删、截图、show_notice、close_popup）
src/menu.rs       MenuAction、弹出菜单构建、菜单点选分发、Esc 导航栈（popup_nav）与循环模式切换
src/tick.rs       100ms 主循环（初始化、事件、磁力、续播、全屏、几何、UI、EOF 子函数）
src/settings.rs   Settings / LoopMode 结构与 settings.txt 原子读写、启动下发与 2s 定期回读
src/adjust.rs     mpv 属性调节（声道模式、字幕位置、直通、EQ 步进），供菜单与设置层共用
src/store.rs      便携根目录与 data/cache/screenshots 路径、旧配置迁移、原子写入、列表与历史持久化
src/util.rs       fmt_time / fmt_speed / fmt_size / to_abs 纯函数工具
src/mpv.rs        libmpv 的极简安全封装（libloading 运行时加载 dll + prop_f64/i64/bool）
src/win32.rs      Win32 窗口操作 + 文件拖放（OLE IDropTarget + WM_DROPFILES 兜底）
src/torrent.rs    磁力链接播放引擎（librqbit 解析/下载 + 本地 127.0.0.1 HTTP Range 流服务）
lib/include/      mpv 头文件（参考用；libmpv-2.dll 不入库，由 fetch_mpv.py 获取）
icons/            应用图标（PNG + ICO），当前使用 01-hologram-neon.ico
docs/             README 引用的截图等文档图片
scripts/          package.py / fetch_mpv.py / embed_icon.py / make_icons.py
tests/            e2e_check.py 端到端实机回归
testdata/         测试视频（Big Buck Bunny 片段，CC BY 3.0）
.cargo/config.toml 不含 target-dir / linker 等绝对路径覆盖，默认输出到项目内 target/
build.bat         一键编译 release 并打包到 dist/
```

### 架构要点

<details>
<summary>展开查看架构与实现细节</summary>

界面层（Slint）→ Rust 控制层（状态同步、事件）→ libmpv 播放内核（解码/硬解/音画同步/字幕）。

- **mpv 嵌入方式**：mpv 以 `wid` 方式嵌入 Slint 窗口，每 100ms 把 mpv 子窗口摆正，尺寸 = 客户区宽减去播放列表侧栏（240px，全屏时为 0）× 客户区满高，**始终不扣控制栏/菜单高度**（mpv 加载视频时会重置子窗口尺寸，需持续校正）。
- **浮层不遮挡画面**：通过 `SetWindowRgn`（`CombineRgn(RGN_DIFF)`）处理 mpv 子窗口可见区域——底部控制栏裁掉 84px，弹出菜单与倍速菜单只挖**自身矩形外扩 2px 的局部孔**，磁力面板走底部裁剪 204px。mpv 子窗口尺寸始终不变，控制栏/菜单显隐时画面不会重排缩放跳动。
- **焦点保持**：mpv 子窗口被 `EnableWindow(FALSE)` 禁用，点击视频不会抢走键盘焦点，快捷键始终有效。
- **文件拖放**：`DragAcceptFiles` + 子类化 WndProc 处理 `WM_DROPFILES`（同时自注册 OLE `IDropTarget`），路径入队后由定时器取走。
- **全屏**：通过 winit `set_fullscreen(Borderless)` 实现；根 Window 不写死 `width/height`，由 Rust 侧设初始尺寸，保证 Slint 布局随窗口缩放/全屏变化。全屏控制栏隐藏时同步用 `ShowCursor(FALSE)` 隐藏鼠标指针（状态变化才调用，保证计数配对）。
- **渲染器选择**：Slint 只启用 `renderer-software`。视频由 libmpv 子窗口独立绘制，控制栏/菜单用软件渲染可避免部分显卡驱动下 femtovg 的 OpenGL 上下文失效导致界面不绘制（Slint 1.19 的 winit 后端不支持独立 PopupWindow 渲染，且 Slint 元素默认被 mpv 子窗口覆盖，故所有面板均窗口内自绘 + `SetWindowRgn` 挖孔）。
- **磁力播放（`src/torrent.rs`）**：后台线程跑独立 tokio 运行时 + librqbit 8.x（纯 Rust BT 引擎，Windows 用 schannel 无需 C 编译器）；主线程通过 channel 收发事件（`Resolved / Ready / Progress / Failed`）。流程：`list_only` 解析元数据（内置 13 个公共 tracker 与 DHT 并行查询、开启 UPnP，超时 60 秒）→ 选最大视频文件 → 复用已拿到的 `torrent_bytes` 建任务并 `only_files` 只下该文件 → 本地 `TcpListener(127.0.0.1:0)` 手写 HTTP 服务（支持 Range/HEAD，206 响应）经 `handle.stream(file_idx)` 转发给 mpv。每 500ms 上报进度与下载速度；`stats.error` 立即上报失败停播。
- **菜单防穿透**：菜单项与遮罩用原生 `TouchArea.clicked`，另设 `video-tap` 回调并在菜单关闭后 300ms 内忽略画面单击暂停，避免松手事件穿透误暂停。右键由子类化 WndProc 成对吞掉 `WM_RBUTTONDOWN` / `WM_RBUTTONUP`，避免 Slint 误判右键按住导致后续左键手势错乱。
- **字幕位置**：底部裁剪同时把 mpv `sub-pos` 设为 `(可见高度/ch)*100 - 4`（30~96%），叠加用户偏移 `sub_pos_offset` 后按 `[2, 97]` 夹取，保证字幕落在可见区域内。
- **文件对话框**：使用 `rfd` 并 `set_parent(winit_window)`（有 owner 的模态对话框，自动居中且打开期间主窗口不可误点）。
- **菜单原地刷新与返回栈**：调节类与勾选类菜单在 `keeps_open` 分支原地重新打开（不经过 `close_popup`），恢复 `popup-index` 高亮；子菜单先 `push_current_to_nav` 再 `set_popup`，Esc 从 `popup_nav` 弹出来路 tag 返回对应菜单。
- **EOF 与异步加载纠正**：`loadfile` 是异步的，`pause` / `eof-reached` 统一用字符串接口读写避免 FLAG 二进制宽度差异；起播后持续纠正 mpv 残留 EOF 暂停态。单曲循环用 `seek_absolute(0)` + `set_pause(false)` 配 1.2s 冷却防重复触发；列表循环取模回绕。
- **比例与音轨属性**：画面比例写 `video-aspect-override`（新版 mpv 已移除 `aspect`，写 `"no"` 恢复自动，读回做浮点归一化避免 `4:3` 变成 `1.333333`）；音轨枚举 `track-list/{i}/type==audio`，写 `aid` 切换；字幕写 `sid` 切换，截图用 `screenshot-to-file`（PNG，`subtitles` 模式）。

</details>

## 开源许可与第三方声明

### 本项目许可

海湾播放器的源代码以 **[GPL-3.0-only](LICENSE)** 发布（仅 GPL 第 3 版，不含“或更高版本”选项）。你可以自由使用、复制、修改和分发本项目，但必须遵守 GPL-3.0 条款，包括：分发修改版或基于本项目的衍生作品时，同样以 GPL-3.0 授权并公开对应的完整源代码，保留版权与许可声明。

选择 GPL-3.0-only 的原因：
1. **与播放内核许可一致**：`scripts/fetch_mpv.py` 默认获取的标准版 mpv（`zhongfly/mpv-winbuild` 的 `mpv-dev-x86_64` 包）包含 GPL 许可的编解码组件（如 x264 等），随 zip 分发该 DLL 时衍生/组合作品需满足 GPL 开源与源码提供要求。
2. **与 UI 框架许可一致**：Slint 1.19 提供 `GPL-3.0-only` / `LicenseRef-Slint-Royalty-free-2.0` / `LicenseRef-Slint-Software-3.0` 三选一授权，本项目明确选用其 **GPL-3.0-only** 授权分支。

> 如果你希望基于本项目的代码做**闭源/商业分发**，不能沿用官方 Releases 附带的 GPL 构建组合，需要自行确认 libmpv 构建方式（如改用经核实的 LGPL 构建）以及 Slint 的 Royalty-free 或商业授权条款，并自行承担合规责任。

### 第三方组件与授权

| 组件 | 版本/来源 | 许可 / 本项目选用方式 | 说明 |
|---|---|---|---|
| **mpv / libmpv / FFmpeg** | `zhongfly/mpv-winbuild` 锁定构建 `2026-12-26-b7b815eabe`（mpv commit `b7b815eabe`） | GPL（标准构建含 GPL 组件，整体随 GPL 条款分发） | `libmpv-2.dll` 不入 Git 仓库，由 `scripts/fetch_mpv.py` 下载并强制校验固定 SHA-256 后随 Release zip 分发。对应源码见 mpv 精确提交（https://github.com/mpv-player/mpv/tree/b7b815eabe3beb235afb02a209cd080a5053eca3 ）与构建仓库锁定 tag（https://github.com/zhongfly/mpv-winbuild/tree/2026-12-26-b7b815eabe ），详细声明随包附在 `THIRD-PARTY-NOTICES.txt` 中。 |
| **Slint** | `1.19`（crates.io） | `GPL-3.0-only`（三选一授权中由本项目选用） | 声明式桌面 UI 框架，官网 https://slint.dev 。 |
| **librqbit** | `8.x`（crates.io） | Apache-2.0 | 纯 Rust BitTorrent 客户端引擎（磁力解析与下载）。 |
| **libloading** | `0.9` | ISC | 运行时动态加载 `libmpv-2.dll`。 |
| **rfd** | `0.18` | MIT | 原生文件打开对话框。 |
| **tokio / url** | `1.x` / `2.x` | MIT / `MIT OR Apache-2.0` | 磁力下载后台异步运行时与 URL 解析。 |
| 其余 Rust 传递依赖 | 见 `Cargo.lock` | MIT / Apache-2.0 / ISC 等 | 具体各 crate 许可以其源码内 LICENSE 与 `Cargo.lock` 为准。 |

### 图标与测试素材说明

- **应用图标**：位于 `icons/`，程序与打包脚本使用 `01-hologram-neon.ico`（PNG/ICO 多尺寸文件由 `scripts/make_icons.py` 加工生成；原始设计大图不随源码仓库分发，保留相关权利）。
- **测试视频**：`testdata/sample.mp4` 片段来自开源动画短片 **《Big Buck Bunny》Sunflower version**，版权归属 **Blender Foundation**（https://www.blender.org/ ，项目主页 https://peach.blender.org/ ），基于 **[Creative Commons Attribution 3.0 Unported (CC BY 3.0)](https://creativecommons.org/licenses/by/3.0/)** 许可使用。此处仅作播放器功能测试与 README 演示画面用途。

### 免责条款

本软件按 GPL-3.0 许可证“原样（AS IS）”提供，不附带任何明示或默示的担保（包括但不限于适销性、特定用途适用性及不侵权担保），详见 `LICENSE` 第 15、16 条。本项目与 mpv、FFmpeg、Slint、Blender Foundation 等上游项目官方均无隶属或背书关系。
