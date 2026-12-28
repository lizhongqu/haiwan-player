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
- **磁力链接边下边播 + 后台缓存**：粘贴 `magnet:?xt=urn:btih:...` 或 40 位 info-hash 即可解析，自动挑最大的视频文件只下该片，本地 HTTP 流交给 mpv 播放，支持随意拖动进度；下载任务与已缓存视频常驻侧栏「磁力任务」分区（按 info-hash 去重、重启仍可找回），切走其他视频不丢进度；下载未完成时关窗可驻留后台继续（系统托盘可控），下完 100% 自动停止上传并归档到 `downloads/`。使用前请先阅读[磁力功能说明与免责声明](#磁力功能说明与免责声明)。
- **字幕与音轨**：`B` 切音轨、`C` 切字幕/加载外挂字幕；字幕延迟 ±0.1s/0.5s、大小缩放（0.5x~2.5x）、位置上下微调面板连续可调，不会被底栏挡住。
- **播放体验**：倍速（0.5x~4x）、循环模式（列表/单曲/顺序，`R` 切换）、AB 循环（`N`）、画面比例（`A`）、画面旋转与去隔行、亮度/对比度/饱和度调节、截图（`S`）。
- **音频高级设置**：声道模式（立体声/单声道混音/仅左右声道）、音频输出设备选择、S/PDIF 与 HDMI 音频直通（外接功放/回音壁用）、音画同步调节。
- **断点续播与历史**：自动记录播放位置（最多 500 条），下次打开同一文件自动跳回上次进度（5 秒以后、95% 之前）；可一键清除。
- **章节跳转与持久化**：支持内嵌章节列表与 `,`/`.` 前后章节跳转；循环模式、比例、声道、字幕偏移等偏好实时原子落盘，强杀/断电不丢。

<details>
<summary>展开查看完整功能细节</summary>

- 打开方式：文件对话框（可多选追加）/ 命令行参数（可多个）/ 拖放文件进窗口。
- 单窗口模式（默认开启，可在右键总菜单勾选开关）：双击文件夹里的新视频或再次启动播放器时，不再新开窗口，而是复用已打开的窗口——立即停掉当前播放，把新视频插入到播放列表当前项后面并播放（已在列表中的直接切换不重复插入），并把窗口唤到前台；同时选中多个文件则整批插入。每个便携目录（含 `HAIWAN_HOME`）各自独立，互不串线。
- 播放 / 暂停：单击画面或空格；播完停在最后一帧，再按播放从头重播；底部蓝色圆形主按钮随状态切换图标。
- 进度条点击或拖动跳转、后退 / 前进 10 秒。
- 倍速菜单：0.5x / 0.75x / 1x / 1.25x / 1.5x / 2x / 3x / 4x，当前档位高亮。
- 音量滑块 / 方向键步进 / M 键一键静音（调音量自动解除静音）。
- 全屏：`F` / `F11` / 双击画面 / 按钮进入，`Esc` 或按钮退出；全屏保留完整控制栏，播放中 3 秒无操作隐藏，暂停/播完保持显示。
- 播放列表侧栏：窗口模式为右侧内联 240px 侧栏，全屏模式为右侧带边框的 268px 上浮面板（不挤压视频分辨率，点面板外或按 `L` 收起）；点击切换、`×` 移除、清空、上一首/下一首、播完自动下一首；列表持久化到 `data/playlist.txt`（自动过滤已不存在的文件）。窄窗口时底栏次要按钮自动收进右键总菜单与快捷键。
- 字幕菜单支持关闭字幕与 `sub-add` 加载外挂字幕；字幕延迟、缩放（0.5x~2.5x）、位置偏移分项可调与重置，菜单不关闭可连续微调。
- 声道模式：自动（auto-safe）/ 立体声 / 单声道混音 / 仅左声道 / 仅右声道（基于 mpv `pan` 滤镜，切换即时生效）。
- 音频输出设备：枚举 `audio-device-list`，勾选实时生效并持久化。
- 音频直通：关闭 / S/PDIF（`ac3,eac3,dts`）/ HDMI（`ac3,eac3,dts,dts-hd,truehd`）。开启直通后普通音箱不出声属正常现象，请外接解码功放/回音壁。
- 右键总菜单：画面上右键弹出，支持 `↑`/`↓` 循环选择、`Enter` 执行、`Esc` 按进入层级逐级返回；调节与勾选类操作原地刷新不闪屏、不丢高亮。
- 设为默认视频播放器：右键总菜单「设为默认视频播放器」勾选（只写 `HKCU`，无需管理员权限）。勾选后会把本程序登记进 Windows「默认应用」候选列表和右键「打开方式」，并自动打开系统「默认应用」设置页——按微软安全要求，最后一步默认确认需在系统页面点一下（Win11 在应用页点「设为默认值」）；取消勾选只移除本程序的注册项与「打开方式」入口，不改 `UserChoice`、不影响你其它播放器的设置。
- **磁力后台驻留与系统托盘**：仅在存在未完成磁力下载任务（解析中或下载中）时，点击关闭按钮才会隐藏窗口转入后台驻留（不退出进程），视频声音画面暂停，磁力下载继续；同时屏幕右下角出现托盘图标，菜单提供「打开海湾播放器」「暂停后台下载 / 继续后台下载」「停止下载并退出后台」。下载到 100% 后自动暂停做种上传；驻留后台状态下任务结束（完成、失败或被停止）会自动撤掉托盘并彻底退出进程，不占后台内存。没有磁力任务时关窗即正常完全退出。
- **唤醒后台驻留**：点击托盘图标（或托盘菜单「打开海湾播放器」）、再次双击桌面视频（经单窗口 IPC 转发）都会唤醒窗口，继续之前的播放或磁力播放。
- **下载与播放解耦、磁力任务常驻**：磁力下载途中切到本地视频只脱离磁力流播放，不杀后台下载任务；侧栏「磁力任务」分区实时显示下载百分比、速度与状态，点击任务项即可切回播放或续下，重启后依然可见。下完 100% 会自动把视频从 `cache/` 归档到 `downloads/` 并使用可读文件名保存（忘了磁力链接也能直接打开），若当时在播该磁力流会自动切到本地文件并续播原位置；侧栏每条任务可单独 `×` 删除，右键菜单「清理临时下载缓存」只清 `cache/` 中未完成的临时数据，不碰已归档视频。
- 冷启动「先备好再亮窗」：窗口先在屏幕外完成首帧完整绘制与 mpv 初始化再移回屏幕中央，打开过程不再出现透明边框或白闪。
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
│  ├─ history.txt      断点续播历史
│  └─ magnets.txt      磁力任务记录（含已缓存视频的归档路径）
├─ cache/              磁力临时下载数据（未完成任务的缓存，可随时清理，不影响已缓存视频）
├─ downloads/          已完成的磁力视频归档（普通本地文件，可逐条删除）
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
- **后台驻留与上传**：有正在下载的磁力任务时关闭窗口会转入后台驻留（任务栏无窗口，仅托盘图标），期间下载继续、上传也继续，请注意上行带宽与流量。若下载已手动暂停，关窗直接退出，已下数据与侧栏任务记录仍保留。文件下到 100% 会自动调用暂停停止做种上传（已建立的本地 HTTP 播放不受影响，已播磁力流仍可从磁盘继续读）；若处于后台驻留态且已无活跃下载，程序随后自动退出。随时可从托盘菜单「暂停后台下载」暂停上传与下载（托盘保持以便继续或退出），或「停止下载并退出后台」彻底结束。
- **磁盘与缓存分离**：未下完的临时数据保存在 `cache/<种子名>/`，下完 100% 后自动归档为 `downloads/` 下的可读文件名（普通本地视频，即使磁力链接丢失也能直接播放）。因 BT 引擎会把未完成文件预置为完整大小，启动时不按文件大小猜测归档，无完成凭据的旧缓存原样保留；若确认某个旧缓存目录已下完，可在该目录放入 `.haiwan-done` 空文件后启动程序迁移。停止任务、切回本地文件或关窗退出都不会删除已下载内容。需要释放空间时：在侧栏「磁力任务」中 `×` 单独删除某一条（只删该视频及其临时缓存，其它视频不受影响）；或用右键总菜单「清理临时下载缓存」只清 `cache/` 中未完成的临时数据，正在下载/暂停续传的任务目录会跳过，`downloads/` 里的已缓存视频不会被触碰。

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
   - 输出 `dist/haiwan-player.exe`、`dist/libmpv-2.dll`、`dist/README.txt`、`dist/LICENSE.txt`（GPL-3.0 全文）、`dist/NOTICE.txt`（本项目版权与许可声明）、`dist/THIRD-PARTY-NOTICES.txt`（第三方许可与源码获取说明）、`dist/THIRD-PARTY-LICENSES.txt`（按 `Cargo.lock` 自动汇总全部 crates.io 依赖的许可证与 NOTICE 原文，含缺文件的 librqbit 等 Apache-2.0 组件），以及可直接上传 GitHub Releases 的 `dist/haiwan-player-<version>-windows-x86_64.zip`（自动 `testzip()` 校验，zip 内顶层为 `haiwan-player/` 目录，上述许可文件均已打入包内）。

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
src/torrent.rs    磁力链接播放/下载引擎（librqbit 解析/下载/暂停 + 本地 127.0.0.1 HTTP Range 流服务）
src/tray.rs       后台驻留系统托盘图标与原生右键菜单（Slint SystemTrayIcon）
src/default_app.rs 设为默认视频播放器（HKCU 注册 + 系统默认应用页）
src/single_instance.rs 单窗口模式与跨进程 IPC 转发
lib/include/      mpv 头文件（参考用；libmpv-2.dll 不入库，由 fetch_mpv.py 获取）
icons/            应用图标（PNG + ICO），当前使用 01-hologram-neon.ico
docs/             README 引用的截图等文档图片
scripts/          package.py / fetch_mpv.py / embed_icon.py / make_icons.py / licenses/（标准许可全文兜底）
tests/            e2e_check.py 端到端实机回归
testdata/         测试视频（Big Buck Bunny 片段，CC BY 3.0）
.cargo/config.toml 不含 target-dir / linker 等绝对路径覆盖，默认输出到项目内 target/
build.bat         一键编译 release 并打包到 dist/
```

### 架构要点

<details>
<summary>展开查看架构与实现细节</summary>

界面层（Slint）→ Rust 控制层（状态同步、事件）→ libmpv 播放内核（解码/硬解/音画同步/字幕）。

- **mpv 嵌入方式**：mpv 以 `wid` 方式嵌入 Slint 窗口，每 100ms 把 mpv 子窗口摆正，宽度 = 客户区宽减去播放列表侧栏（窗口模式 240px，全屏为 0）；窗口模式直接收缩子窗口底边到控制栏（84px）或磁力面板上方，自愈 MPO 覆盖层或切文件后 mpv 重置窗口盖住底栏；**全屏模式子窗口宽高恒为客户区满值**，控制栏显隐、浮动播放列表与弹出菜单一律靠 `SetWindowRgn` 挖孔露出，彻底避免自动隐藏控制栏时画面缩放抖动（禁用 mpv 自带拖放、禁 `autofit`/`auto-window-resize`），并做句柄/位置/精确区域三重自愈校验。
- **浮层不遮挡画面**：`SetWindowRgn`（`CombineRgn(RGN_DIFF)`）按各浮层自身矩形外扩 14 逻辑像素（露出圆角与阴影）挖局部孔，孔集变化时重设、无变化时用 `RGN_XOR` 精确比对避免重复 `SetWindowRgn` 闪烁；全屏 `sub-pos` 基准按可见高度换算且不随控制栏显隐跳动。
- **冷启动两段式亮窗**：Slint 软件渲染 `show()` 先亮原生窗口再排队重绘，softbuffer 按 damage 区域 `BitBlt` 会导致首帧未覆盖像素 alpha=0 透出桌面。因此冷启动先把窗口 `SetWindowPos` 移到屏幕外 `(-30000, -30000)` 再 `app.show()` 预热满 350ms，强制全窗失效重绘完成后移回原位置并置前台，用户第一眼看到的就是完整实心画面。
- **后台驻留与事件循环**：关窗回调中若有磁力下载任务，先显示 `SystemTrayIcon` 托盘，再用 Win32 `ShowWindow(SW_HIDE)` 隐藏原生窗口（**不调 `app.hide()`**——Slint 1.19 的 `Window::hide()` 会释放窗口 `KeepAlive`，计数归零时 Slint 会立即向事件循环投递 `quit_event_loop` 退出后台），最后返回 `KeepWindowShown` 保留窗口组件与 `KeepAlive`；后台 tick 分支只轮询磁力事件与 IPC，不再读取 mpv 属性以降低占用；唤醒时用 `ShowWindow(SW_RESTORE)` + 全窗重绘恢复。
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

版权声明见仓库根目录 `NOTICE`（`Copyright (C) 2026 Haiwan Player contributors`）；`LICENSE` 保持 GPL-3.0 原文逐字不变，便于工具与平台自动识别。

选择 GPL-3.0-only 的原因：
1. **与播放内核许可一致**：`scripts/fetch_mpv.py` 默认获取的标准版 mpv（`zhongfly/mpv-winbuild` 的 `mpv-dev-x86_64` 包）包含 GPL 许可的编解码组件（如 x264 等），随 zip 分发该 DLL 时衍生/组合作品需满足 GPL 开源与源码提供要求。
2. **与 UI 框架许可一致**：Slint 1.19 提供 `GPL-3.0-only` / `LicenseRef-Slint-Royalty-free-2.0` / `LicenseRef-Slint-Software-3.0` 三选一授权，本项目明确选用其 **GPL-3.0-only** 授权分支。

> 如果你希望基于本项目的代码做**闭源/商业分发**，不能沿用官方 Releases 附带的 GPL 构建组合，需要自行确认 libmpv 构建方式（如改用经核实的 LGPL 构建）以及 Slint 的 Royalty-free 或商业授权条款，并自行承担合规责任。

### 第三方组件与授权

| 组件 | 版本/来源 | 许可 / 本项目选用方式 | 说明 |
|---|---|---|---|
| **mpv / libmpv / FFmpeg** | `zhongfly/mpv-winbuild` 锁定构建 `2026-12-26-b7b815eabe`（mpv commit `b7b815eabe`） | GPL（标准构建含 GPL 组件，整体随 GPL 条款分发） | `libmpv-2.dll` 不入 Git 仓库，由 `scripts/fetch_mpv.py` 下载并强制校验固定 SHA-256 后随 Release zip 分发。对应源码见 mpv 精确提交（https://github.com/mpv-player/mpv/tree/b7b815eabe3beb235afb02a209cd080a5053eca3 ）与构建仓库锁定 tag（https://github.com/zhongfly/mpv-winbuild/tree/2026-12-26-b7b815eabe ），详细声明随包附在 `THIRD-PARTY-NOTICES.txt` 中。 |
| **Slint** | `1.19`（crates.io） | `GPL-3.0-only`（三选一授权中由本项目选用） | 声明式桌面 UI 框架，官网 https://slint.dev 。 |
| **librqbit** | `8.x`（crates.io） | Apache-2.0 | 纯 Rust BitTorrent 客户端引擎（磁力解析与下载）；其及全部传递依赖的许可证/NOTICE 原文随包附在 `THIRD-PARTY-LICENSES.txt`。 |
| **libloading** | `0.9` | ISC | 运行时动态加载 `libmpv-2.dll`。 |
| **rfd** | `0.18` | MIT | 原生文件打开对话框。 |
| **tokio / url** | `1.x` / `2.x` | MIT / `MIT OR Apache-2.0` | 磁力下载后台异步运行时与 URL 解析。 |
| 其余 Rust 传递依赖 | 见 `Cargo.lock` | MIT / Apache-2.0 / ISC 等 | 具体各 crate 许可以其源码内 LICENSE 与 `Cargo.lock` 为准。 |

### 图标与测试素材说明

- **应用图标**：位于 `icons/`，三套图标均为本项目原创设计并随本项目按 **GPL-3.0-only** 授权；程序与打包脚本使用 `01-hologram-neon.ico`（PNG/ICO 多尺寸文件由 `scripts/make_icons.py` 加工生成；原始设计大图不随源码仓库分发）。
- **测试视频**：`testdata/sample.mp4` 片段来自开源动画短片 **《Big Buck Bunny》Sunflower version**，版权归属 **Blender Foundation**（https://www.blender.org/ ，项目主页 https://peach.blender.org/ ），基于 **[Creative Commons Attribution 3.0 Unported (CC BY 3.0)](https://creativecommons.org/licenses/by/3.0/)** 许可使用。此处仅作播放器功能测试与 README 演示画面用途。

### 免责条款

本软件按 GPL-3.0 许可证“原样（AS IS）”提供，不附带任何明示或默示的担保（包括但不限于适销性、特定用途适用性及不侵权担保），详见 `LICENSE` 第 15、16 条。本项目与 mpv、FFmpeg、Slint、Blender Foundation 等上游项目官方均无隶属或背书关系。
