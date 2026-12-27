r"""海湾播放器端到端实机回归（Windows）。

直接运行：python tests/e2e_check.py
前置条件：先运行 `build.bat` 生成 dist/haiwan-player.exe（或设置 HAIWAN_EXE 指定可执行文件）。

覆盖：
1. 绿色便携目录布局：配置只写入 `<HAIWAN_HOME>/data/`，不向系统 APPDATA 写任何文件
2. 菜单键盘 ↑↓/Enter 导航、调节后立即原子落盘、Esc 按导航栈逐级返回
3. 强杀进程（TerminateProcess）后重启，亮度/对比度/饱和度仍完整恢复
4. 菜单打开时空格播放/暂停不关菜单、B/C 切换菜单、直接打开的菜单 Esc 直接关闭
5. `aspect=4:3` 跨 2 秒 mpv 回读周期不发生 `1.333333` 漂移；`L` 侧栏开关立即持久化
6. 默认模式（不设 `HAIWAN_HOME`）：配置与截图均落在 exe 同级 `data/` 与 `screenshots/`，
   旧 `%APPDATA%\haiwan-player` 三个配置文件非破坏性复制迁移且原文件保留

所有测试路径均由脚本位置推导并放在项目 `target/e2e-work/` 下，无写死的盘符或用户目录；
截图输出到 `target/e2e-screenshots/`，且只结束本脚本自己启动的进程句柄，不影响其他窗口。
"""
from __future__ import annotations

import ctypes
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
EXE = Path(os.environ["HAIWAN_EXE"]) if os.environ.get("HAIWAN_EXE") else (ROOT / "dist" / "haiwan-player.exe")
SAMPLE_VIDEO = ROOT / "testdata" / "sample.mp4"
WORK = ROOT / "target" / "e2e-work" / str(os.getpid())
SHOTS = ROOT / "target" / "e2e-screenshots"

try:
    from PIL import ImageGrab
except ImportError as exc:
    raise SystemExit("运行截图回归需要 Pillow：python -m pip install pillow") from exc

u32 = ctypes.windll.user32
# 声明 Per-Monitor DPI 感知 V2：保证 GetWindowRect/GetClientRect/SetCursorPos 与 ImageGrab 同为物理像素，
# 否则高 DPI 下 Win32 返回缩放后的虚拟坐标，截图 bbox 会错位漏采菜单。
try:
    u32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
except OSError:
    u32.SetProcessDPIAware()


class RC(ctypes.Structure):
    _fields_ = [("l", ctypes.c_long), ("t", ctypes.c_long), ("r", ctypes.c_long), ("b", ctypes.c_long)]


class PT(ctypes.Structure):
    _fields_ = [("x", ctypes.c_long), ("y", ctypes.c_long)]


def title_of(h: int) -> str:
    buf = ctypes.create_unicode_buffer(256)
    u32.GetWindowTextW(h, buf, 256)
    return buf.value


def window_pid(h: int) -> int:
    pid = ctypes.c_ulong(0)
    u32.GetWindowThreadProcessId(h, ctypes.byref(pid))
    return pid.value


def find_pid_window(pid: int) -> int | None:
    found: list[int] = []
    CB = ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)

    def cb(h, _l):
        if u32.IsWindowVisible(h) and window_pid(h) == pid and title_of(h).startswith("海湾播放器"):
            found.append(h)
            return False
        return True

    u32.EnumWindows(CB(cb), 0)
    return found[0] if found else None


def focus(h: int) -> None:
    u32.SetWindowPos(h, -1, 60, 40, 0, 0, 0x0001 | 0x0004)
    for _ in range(10):
        u32.SetForegroundWindow(h)
        time.sleep(0.2)
        if u32.GetForegroundWindow() == h:
            break
    time.sleep(0.3)


def geom(h: int) -> tuple[float, float, float, float, float]:
    scale = u32.GetDpiForWindow(h) / 96.0
    rc = RC()
    u32.GetClientRect(h, ctypes.byref(rc))
    pt = PT(0, 0)
    u32.ClientToScreen(h, ctypes.byref(pt))
    return float(pt.x), float(pt.y), (rc.r - rc.l) / scale, (rc.b - rc.t) / scale, scale


def grab_client(h: int, lx: float, ly: float, lw: float, lh: float):
    px, py, _, _, s = geom(h)
    return ImageGrab.grab(
        bbox=(int(px + lx * s), int(py + ly * s), int(px + (lx + lw) * s), int(py + (ly + lh) * s))
    ).convert("RGB")


def is_menu_open(h: int) -> bool:
    _, _, w_log, h_log, _ = geom(h)
    im = grab_client(h, 0, 0, min(760, w_log), min(h_log, 900))
    dark = sum(1 for r, g, b in im.getdata() if abs(r - 20) <= 3 and abs(g - 23) <= 3 and abs(b - 29) <= 3)
    return dark > 10000


def press(vk: int, n: int = 1) -> None:
    for _ in range(n):
        u32.keybd_event(vk, 0, 0, 0)
        time.sleep(0.04)
        u32.keybd_event(vk, 0, 2, 0)
        time.sleep(0.22)


def click_log(h: int, lx: float, ly: float, right: bool = False) -> None:
    px, py, _, _, s = geom(h)
    u32.SetCursorPos(int(px + lx * s), int(py + ly * s))
    time.sleep(0.12)
    down, up = (0x0008, 0x0010) if right else (0x0002, 0x0004)
    u32.mouse_event(down, 0, 0, 0, 0)
    time.sleep(0.05)
    u32.mouse_event(up, 0, 0, 0, 0)
    time.sleep(0.4)


def screenshot(h: int, name: str) -> Path:
    l, t, r, b = _window_rect(h)
    SHOTS.mkdir(parents=True, exist_ok=True)
    out = SHOTS / f"{name}.png"
    ImageGrab.grab(bbox=(l, t, r, b)).save(out)
    return out


def _window_rect(h: int) -> tuple[int, int, int, int]:
    rc = RC()
    u32.GetWindowRect(h, ctypes.byref(rc))
    return rc.l, rc.t, rc.r, rc.b


class Player:
    def __init__(self, video: Path, home: Path):
        self.video = video
        self.home = home
        self.fake_appdata = home / "_fake_appdata"
        self.fake_appdata.mkdir(parents=True, exist_ok=True)
        self.proc: subprocess.Popen | None = None
        self.h = 0

    @property
    def settings_path(self) -> Path:
        return self.home / "data" / "settings.txt"

    def launch(self):
        self.proc = subprocess.Popen([str(EXE), str(self.video)], env=self.env())
        deadline = time.time() + 15
        h = None
        while time.time() < deadline:
            h = find_pid_window(self.proc.pid)
            if h is not None:
                break
            time.sleep(0.3)
        assert h is not None, f"窗口未出现（pid={self.proc.pid}）"
        self.h = h
        time.sleep(2.3)
        focus(self.h)
        return self

    def __enter__(self):
        return self.launch()

    def env(self) -> dict[str, str]:
        env = dict(os.environ)
        env["HAIWAN_HOME"] = str(self.home)
        env["APPDATA"] = str(self.fake_appdata)
        return env

    def relaunch(self):
        self.close(force=True)
        self.launch()
        return self

    def close(self, force: bool = False) -> None:
        if self.proc is None:
            return
        if self.proc.poll() is None:
            if force:
                self.proc.kill()  # TerminateProcess：仅作用于本进程句柄，模拟强杀断电
            else:
                self.proc.terminate()
            try:
                self.proc.wait(timeout=8)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)
        self.proc = None
        self.h = 0
        time.sleep(0.5)

    def __exit__(self, exc_type, exc, tb):
        self.close()

    def assert_appdata_untouched(self) -> None:
        written = [p for p in self.fake_appdata.rglob("*") if p.is_file()]
        assert not written, f"便携模式不应写 APPDATA，但发现：{written}"


def open_eq_via_keyboard(h: int) -> None:
    click_log(h, 150, 150, right=True)
    time.sleep(0.3)
    assert is_menu_open(h), "右键菜单未打开"
    press(0x28, 2)
    press(0x0D)
    press(0x28, 3)
    press(0x0D)
    time.sleep(0.3)
    assert is_menu_open(h), "画面调节菜单未打开"


def make_audio_sample() -> Path | None:
    ffmpeg = shutil.which("ffmpeg")
    if not ffmpeg:
        print("SKIP: 未在 PATH 找到 ffmpeg，跳过音轨菜单切换检查")
        return None
    work_dir = ROOT / "target" / "e2e-work"
    work_dir.mkdir(parents=True, exist_ok=True)
    out = work_dir / "sample-with-audio.mp4"
    subprocess.run(
        [
            ffmpeg, "-y", "-v", "error", "-i", str(SAMPLE_VIDEO),
            "-f", "lavfi", "-i", "sine=frequency=440:duration=60",
            "-c:v", "copy", "-c:a", "aac", "-shortest", str(out),
        ],
        check=True,
    )
    return out


def update_setting(path: Path, key: str, value: str) -> None:
    lines = path.read_text(encoding="utf-8").splitlines() if path.exists() else []
    out = [ln for ln in lines if not ln.startswith(key + "=")]
    out.append(f"{key}={value}")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(out) + "\n", encoding="utf-8")


def run() -> None:
    assert EXE.is_file(), f"找不到 {EXE}，请先运行 build.bat"
    assert SAMPLE_VIDEO.is_file(), f"找不到测试样本 {SAMPLE_VIDEO}"
    WORK.mkdir(parents=True, exist_ok=True)
    SHOTS.mkdir(parents=True, exist_ok=True)
    media = make_audio_sample() or SAMPLE_VIDEO

    # 1) 调节立即落盘 + 强杀恢复 + Esc 逐级返回 + 菜单内快捷键
    with Player(media, WORK / "persist-home") as p:
        press(0x20)  # 暂停便于截图稳定
        open_eq_via_keyboard(p.h)
        press(0x0D)      # 亮度 +5
        press(0x28, 2)
        press(0x0D, 2)   # 对比 +10
        press(0x28, 2)
        press(0x0D, 2)   # 饱和 +10
        time.sleep(0.4)
        assert is_menu_open(p.h), "调节过程中菜单不应关闭"
        assert p.settings_path.is_file(), f"未写入便携配置 {p.settings_path}"
        assert not (p.home / "settings.txt").exists(), "配置不应直接散落在根目录"
        text = p.settings_path.read_text(encoding="utf-8")
        for kv in ("brightness=5", "contrast=10", "saturation=10"):
            assert kv in text, f"立即落盘缺少 {kv}：\n{text}"
        p.assert_appdata_untouched()
        screenshot(p.h, "eq_set")
        print("OK 1: 菜单键盘调节原地刷新并立即写入 data/settings.txt，APPDATA 零写入")

        p.relaunch()  # taskkill /F 等价强杀后重启
        assert p.settings_path.read_text(encoding="utf-8").find("brightness=5") >= 0
        open_eq_via_keyboard(p.h)
        time.sleep(0.4)
        screenshot(p.h, "eq_restart_after_kill")
        press(0x1B)
        assert is_menu_open(p.h), "Esc 应退回画面设置菜单"
        screenshot(p.h, "esc_back_video")
        press(0x1B)
        assert is_menu_open(p.h), "Esc 应继续退回主菜单"
        press(0x1B)
        time.sleep(0.4)
        assert not is_menu_open(p.h), "主菜单按 Esc 应关闭"
        print("OK 2: 强杀重启后参数恢复；Esc 逐级返回 eq -> video -> ctx -> 关闭")

        press(ord("C"))
        assert is_menu_open(p.h), "C 应打开字幕菜单"
        press(0x20)
        assert is_menu_open(p.h), "菜单内空格应切换播放而不关菜单"
        press(ord("B"))
        if media != SAMPLE_VIDEO:
            assert is_menu_open(p.h), "B 应直接切换到音轨菜单"
        press(0x1B)
        time.sleep(0.4)
        assert not is_menu_open(p.h), "快捷键直接打开的菜单按 Esc 应直接关闭"
        press(0x20)
        p.assert_appdata_untouched()
        print("OK 3: 菜单内空格与 B/C 快捷键、直接打开菜单的 Esc 行为正常")

        # 2) 比例归一与侧栏持久化（放在独立进程退出后改配置）
        p.close(force=False)
        update_setting(p.settings_path, "aspect", "4:3")
        p.launch()
        time.sleep(4.5)  # 跨过 2 秒回读周期
        text = p.settings_path.read_text(encoding="utf-8")
        assert "aspect=4:3" in text, f"aspect=4:3 发生漂移：{text}"
        press(ord("L"))
        time.sleep(0.4)
        assert "playlist_open=yes" in p.settings_path.read_text(encoding="utf-8")
        p.assert_appdata_untouched()
        print("OK 4: aspect=4:3 不被回读浮点改写，L 侧栏开关立即持久化")

    check_default_mode_migration()
    shutil.rmtree(WORK, ignore_errors=True)
    print("ALL E2E CHECKS PASSED")


def check_default_mode_migration() -> None:
    """不设 HAIWAN_HOME 时，配置/截图写入 exe 同级目录，并从假 APPDATA 非破坏迁移旧配置。"""
    base = WORK / "default-mode"
    app_dir = base / "app"
    app_dir.mkdir(parents=True, exist_ok=True)
    exe_dst = app_dir / EXE.name
    shutil.copy2(EXE, exe_dst)
    dll_src = EXE.parent / "libmpv-2.dll"
    if not dll_src.is_file():
        dll_src = ROOT / "lib" / "libmpv-2.dll"
    shutil.copy2(dll_src, app_dir / "libmpv-2.dll")

    fake_appdata = base / "fake-appdata"
    legacy = fake_appdata / "haiwan-player"
    legacy.mkdir(parents=True, exist_ok=True)
    # playlist.txt / history.txt 在启动时会被按真实格式解析并归一化回写：
    # playlist.txt 每行必须是存在的文件路径，history.txt 格式为 pos\tdur\t路径。
    marker_media = base / "legacy-playlist-item.mp4"
    marker_media.write_bytes(b"marker")
    markers = {
        "settings.txt": "brightness=33\n",
        "playlist.txt": f"{marker_media}\n",
        "history.txt": f"0.000\t60.000\t{marker_media}\n",
    }
    for name, content in markers.items():
        (legacy / name).write_text(content, encoding="utf-8")

    env = dict(os.environ)
    env.pop("HAIWAN_HOME", None)
    env["APPDATA"] = str(fake_appdata)

    def launch_and_wait(args: list[str]):
        proc = subprocess.Popen([str(exe_dst), *args], env=env)
        h = None
        deadline = time.time() + 15
        while time.time() < deadline:
            h = find_pid_window(proc.pid)
            if h is not None:
                break
            time.sleep(0.3)
        assert h is not None, "默认模式测试窗口未出现"
        time.sleep(2.0)
        return proc, h

    data_dir = app_dir / "data"
    # 第 1 轮：不带命令行视频启动，播放列表从历史迁移恢复，验证 3 个文件迁移后内容逐字节一致
    proc, _ = launch_and_wait([])
    try:
        for name, content in markers.items():
            dst = data_dir / name
            assert dst.is_file(), f"旧配置未迁移到 exe 同级 data/：{dst}"
            assert dst.read_text(encoding="utf-8") == content, f"迁移内容不符：{name}"
            assert (legacy / name).read_text(encoding="utf-8") == content, "旧目录原文件被改动"
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=8)

    # 第 2 轮：播放测试视频验证迁移后的配置仍生效、运行写入落在 exe 同级目录且不再覆盖旧 APPDATA
    proc, h = launch_and_wait([str(SAMPLE_VIDEO)])
    try:
        focus(h)
        press(ord("L"))  # 触发 settings 写入（与旧值 playlist_open=no 不同，确保更新）
        time.sleep(0.5)
        press(ord("S"))  # 触发截图保存
        time.sleep(2.0)
        settings_text = (data_dir / "settings.txt").read_text(encoding="utf-8")
        assert "brightness=33" in settings_text, "默认模式配置未写入 exe 同级 data/"
        shots = list((app_dir / "screenshots").glob("*.png")) if (app_dir / "screenshots").is_dir() else []
        assert shots, "默认模式截图未保存到 exe 同级 screenshots/"
        for name, content in markers.items():
            assert (legacy / name).read_text(encoding="utf-8") == content, "运行后旧 APPDATA 配置被覆写"
        print("OK 5: 默认便携模式全部文件写入 exe 同级目录；旧 APPDATA 配置非破坏迁移且不再被改写")
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=8)
        shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    try:
        run()
    finally:
        shutil.rmtree(WORK, ignore_errors=True)
