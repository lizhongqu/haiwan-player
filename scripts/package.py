"""一键构建并打包绿色便携版（不写死任何本机绝对路径）。

产物：
- dist/haiwan-player.exe          可直接双击运行的程序
- dist/libmpv-2.dll               随附的 libmpv 内核
- dist/LICENSE.txt                GPL-3.0 许可证全文（对应仓库 LICENSE）
- dist/NOTICE.txt                 本项目版权与许可声明（对应仓库 NOTICE）
- dist/THIRD-PARTY-NOTICES.txt    第三方开源组件许可与源码获取说明
- dist/THIRD-PARTY-LICENSES.txt   全部 Rust 依赖的许可证/NOTICE 原文汇总
- dist/haiwan-player-<version>-windows-x86_64.zip
                                  可直接上传 GitHub Releases 的解压即用压缩包

所有路径均从脚本位置（项目根目录）或 `cargo metadata` 动态推导；找不到 libmpv-2.dll 时
先运行 `python scripts/fetch_mpv.py` 获取。
"""
from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import zipfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(Path(__file__).resolve().parent))
import embed_icon  # noqa: E402
import fetch_mpv  # noqa: E402

DLL_NAME = "libmpv-2.dll"
EXE_NAME = "haiwan-player.exe"
LICENSES_DIR = Path(__file__).resolve().parent / "licenses"

# 英文 Windows / CI 环境 stdout 可能为 cp1252，避免输出中文报错
for _stream in (sys.stdout, sys.stderr):
    if _stream is not None and hasattr(_stream, "reconfigure"):
        _stream.reconfigure(encoding="utf-8", errors="replace")

README_TXT = """海湾播放器（Haiwan Player）绿色便携版
=====================================

1. 解压后整个文件夹放在一起，双击 haiwan-player.exe 即可使用（无需安装）。
   首次运行如出现 Windows SmartScreen 蓝色提示，可点「更多信息」->「仍要运行」
   （个人开源软件未购买代码签名证书），或自行从源码编译验证。
2. 本程序为绿色便携模式，所有数据都保存在程序所在目录下：
   - data/settings.txt   播放与菜单偏好设置
   - data/playlist.txt   播放列表
   - data/history.txt    断点续播历史
   - data/magnets.txt    磁力任务记录（含已缓存视频的归档路径）
   - cache/              磁力临时下载数据（可随时清理，不影响已缓存视频）
   - downloads/          已完成的磁力视频归档目录（普通本地文件，单独删除互不影响）
   - screenshots/        截图保存目录
3. 常用快捷键：空格 播放/暂停，方向键 快退快进/音量，F 全屏，B 音轨，C 字幕，
   A 画面比例，R 循环模式，N AB 循环，S 截图，L 播放列表，鼠标右键 更多菜单，? 快捷键帮助。
   全屏时「列表」按钮同样可用，展开为右侧上浮面板，不挤压视频分辨率（点面板外或按 L 收起）；
   窄窗口下循环/音轨/字幕/截图按钮收进右键总菜单与快捷键。
4. 设为默认播放器：右键主菜单勾选「设为默认视频播放器」后会弹出 Windows 默认应用设置页，
   在列表中找到「海湾播放器」并点「设为默认值」即可（取消勾选只移除本软件注册项）。
   单窗口模式默认开启：双击新视频会在当前窗口插入播放列表并播放，不再重复开窗（可在右键菜单关闭）。
5. 磁力后台缓存与托盘：有正在下载的磁力任务时关闭窗口，视频暂停、磁力下载转后台继续（任务栏
   只留右下角托盘图标）；点托盘图标或双击新视频可唤醒窗口。下完 100% 自动停止上传，后台任务
   结束后程序自动退出；下载已手动暂停时关窗直接退出（侧栏任务与缓存保留）；没有磁力任务时
   关窗即完全退出。切到本地视频不会中断磁力下载。
   下载中的任务与已缓存视频常驻侧栏「磁力任务」分区，切走本地视频或重启程序后仍可点回播放；
   下完 100% 会自动归档到 downloads/ 并改用可读文件名保存，忘了磁力链接也能直接打开。
   启动时不会按文件大小猜测归档旧缓存（未完成文件会被预置为完整大小）；若确认某个旧缓存
   目录已下完，放入 .haiwan-done 空文件后启动即可迁移。
   侧栏每条任务可单独 × 删除（只删该视频及其临时缓存，不影响其它）；右键菜单
   「清理临时下载缓存」只清 cache/ 中未完成的临时数据，不会删掉 downloads/ 里的已缓存视频。
6. 磁力功能仅供播放你有权访问的内容，请遵守版权法规。BT 下载时会向其他节点上传分片，
   公网 IP 对做种节点可见，详情见仓库 README.md「磁力功能说明与免责声明」。
7. 本软件以 GPL-3.0-only 开源发布（见 LICENSE.txt），完整源代码与使用说明：
   https://github.com/lizhongqu/haiwan-player
   第三方组件许可说明见 THIRD-PARTY-NOTICES.txt，全部依赖许可原文见 THIRD-PARTY-LICENSES.txt。
   如需把数据放到别处，可设置环境变量 HAIWAN_HOME 指定根目录。
"""


def find_cargo() -> tuple[Path, Path]:
    """返回 (cargo, rustc) 路径；优先 PATH，其次 rustup 的 stable GNU 工具链目录。"""
    on_path = shutil.which("cargo")
    if on_path:
        cargo = Path(on_path)
        rustc = cargo.with_name("rustc.exe")
        if rustc.is_file():
            return cargo, rustc
    rustup_home = Path(os.environ.get("RUSTUP_HOME") or (Path.home() / ".rustup"))
    for cargo in sorted((rustup_home / "toolchains").glob("stable-*/bin/cargo.exe")):
        rustc = cargo.with_name("rustc.exe")
        if rustc.is_file():
            return cargo, rustc
    raise SystemExit("找不到 cargo。请先通过 https://rustup.rs 安装 stable-x86_64-pc-windows-gnu 工具链。")


def cargo_env(rustc: Path) -> dict[str, str]:
    """把工具链 bin 与 self-contained 目录加入 PATH，保证能找到 dlltool.exe / ld.exe。"""
    env = dict(os.environ)
    env.pop("CARGO_ENCODED_RUSTFLAGS", None)
    env.pop("RUSTFLAGS", None)
    extra = [str(rustc.parent)]
    sc = rustc.parent.parent / "lib" / "rustlib" / "x86_64-pc-windows-gnu" / "bin" / "self-contained"
    if sc.is_dir():
        extra.append(str(sc))
    env["PATH"] = os.pathsep.join(extra + [env.get("PATH", "")])
    return env


def package_version() -> str:
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    m = re.search(r'^version\s*=\s*"([^"]+)"', text, flags=re.M)
    return m.group(1) if m else "0.0.0"


def third_party_notices() -> str:
    mpv_tag = fetch_mpv.PINNED_RELEASE_TAG
    mpv_asset = fetch_mpv.PINNED_ASSET_NAME
    mpv_sha = fetch_mpv.PINNED_ASSET_SHA256
    return f"""海湾播放器（Haiwan Player）第三方开源组件声明
======================================================

本软件主体代码以 GNU General Public License v3.0 (GPL-3.0-only) 发布，
完整许可证文本见同目录 LICENSE.txt。
项目源码与构建脚本：https://github.com/lizhongqu/haiwan-player

1. mpv / libmpv / FFmpeg（随本压缩包附带的 libmpv-2.dll）
   - 构建来源：{mpv_tag}（zhongfly/mpv-winbuild）
   - 原始归档：{mpv_asset}
   - 归档 SHA-256：{mpv_sha}
   - 许可证：标准版 mpv 构建包含 GPL 许可组件（含 FFmpeg、x264 等），整体受 GNU GPL 约束。
     本程序通过 GPL-3.0-only 与该组件组合分发，遵循 GPL-3.0 全部条款。
   - mpv 内核精确 commit：b7b815eabe3beb235afb02a209cd080a5053eca3
     https://github.com/mpv-player/mpv/commit/b7b815eabe3beb235afb02a209cd080a5053eca3
   - 对应源代码与构建脚本获取方式（GPL 第 6 条 Corresponding Source）：
     * 上游构建仓库（含构建脚本、依赖版本锁定与补丁）：
       https://github.com/zhongfly/mpv-winbuild/tree/{mpv_tag}
       https://github.com/zhongfly/mpv-winbuild/releases/tag/{mpv_tag}
       构建流水线记录：https://github.com/zhongfly/mpv-winbuild/actions/runs/51944696243
     * 本仓库固定镜像 Release（长期保存上述未修改原始压缩包，不受上游滚动清理影响）：
       https://github.com/lizhongqu/haiwan-player/releases/tag/{fetch_mpv.MIRROR_RELEASE_TAG}
     * 本仓库打包脚本 scripts/fetch_mpv.py 固定了归档 SHA-256，确保从压缩包可重现同一 libmpv-2.dll。
     * mpv 官方源码：https://github.com/mpv-player/mpv/tree/b7b815eabe3beb235afb02a209cd080a5053eca3
     * FFmpeg 官方源码：https://ffmpeg.org/download.html
   - 说明：mpv 以动态链接库（DLL）形式独立加载运行。

2. Slint（界面框架，静态链接进 haiwan-player.exe）
   - 版本：1.19.x（详见仓库 Cargo.lock）
   - 许可：Slint 提供三选一授权，本项目选用 GPL-3.0-only 分支。
   - 官网：https://slint.dev ；源码：https://github.com/slint-ui/slint

3. librqbit（磁力链接 BitTorrent 引擎，静态链接）
   - 版本：8.x
   - 许可证：Apache License 2.0
   - 源码与许可证全文：https://github.com/ikatson/rqbit
   - 其依赖的 Rust 开源 crate（如 tokio、url、reqwest 等）分别采用 MIT / Apache-2.0 / ISC
     等宽松许可证，具体版本与声明见源码仓库 Cargo.lock 及各 crate 内 LICENSE 文件。

4. 其它直接 Rust 依赖
   - libloading 0.9（ISC）：https://github.com/nagisa/rust_libloading
   - rfd 0.18（MIT）：https://github.com/PolyMeilex/rfd

商标与第三方关系声明：本项目与 mpv、FFmpeg、Slint、Blender Foundation 官方均无隶属关系。
测试与演示素材《Big Buck Bunny》版权归 Blender Foundation 所有，按 CC BY 3.0 使用。

随包附带的 THIRD-PARTY-LICENSES.txt 汇总了 Cargo.lock 中全部 crates.io 依赖（含传递依赖）
的许可证与 NOTICE 原文；本项目未修改任何依赖源码。
"""


def _crate_spdx(crate_dir: Path | None) -> str:
    if crate_dir is None:
        return ""
    toml = crate_dir / "Cargo.toml"
    if not toml.is_file():
        return ""
    try:
        m = re.search(r'^license\s*=\s*"([^"]+)"', toml.read_text(encoding="utf-8"), flags=re.M)
    except OSError:
        return ""
    return m.group(1) if m else ""


def _std_license_text(spdx: str) -> str | None:
    """SPDX 复合表达式中挑一个本地已有的标准许可全文作为兜底（覆盖缺 LICENSE 文件的 crate）。"""
    if not spdx:
        return None
    tokens = re.split(r"\s+(?:OR|AND)\s+|[/\s]+", spdx.replace("(", "").replace(")", ""))
    for tok in tokens:
        p = ROOT / "LICENSE" if tok == "GPL-3.0-only" else LICENSES_DIR / f"{tok}.txt"
        if p.is_file():
            try:
                return p.read_text(encoding="utf-8")
            except OSError:
                pass
    return None


def third_party_license_bundle() -> str:
    """按 Cargo.lock 汇总全部 crates.io 依赖的许可证/NOTICE 原文（相同正文合并去重）。"""
    lock = (ROOT / "Cargo.lock").read_text(encoding="utf-8")
    pkgs: list[tuple[str, str]] = []
    for block in lock.split("[[package]]")[1:]:
        name = re.search(r'^name\s*=\s*"([^"]+)"', block, flags=re.M)
        ver = re.search(r'^version\s*=\s*"([^"]+)"', block, flags=re.M)
        src = re.search(r'^source\s*=\s*"([^"]+)"', block, flags=re.M)
        if name and ver and src and src.group(1).startswith("registry+"):
            pkgs.append((name.group(1), ver.group(1)))

    cargo_home = Path(os.environ.get("CARGO_HOME") or (Path.home() / ".cargo"))
    src_roots = sorted(cargo_home.glob("registry/src/*"))
    groups: dict[str, dict[str, object]] = {}
    missing: list[str] = []
    seen: set[tuple[str, str]] = set()

    for name, ver in pkgs:
        if (name, ver) in seen:
            continue
        seen.add((name, ver))
        crate_dir = next(
            (r / f"{name}-{ver}" for r in src_roots if (r / f"{name}-{ver}").is_dir()), None
        )
        spdx = _crate_spdx(crate_dir)
        texts: list[str] = []
        if crate_dir is not None:
            for f in sorted(crate_dir.iterdir()):
                if not f.is_file() or f.stat().st_size > 100_000:
                    continue
                if f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE")):
                    try:
                        texts.append(f.read_text(encoding="utf-8-sig", errors="replace"))
                    except OSError:
                        pass
        if not texts:
            std = _std_license_text(spdx)
            if std:
                texts.append(std)
        if not texts:
            missing.append(f"  - {name} {ver} [{spdx or '未声明'}] https://crates.io/crates/{name}/{ver}")
            continue
        body = "\n\n".join(t.strip() for t in texts)
        key = hashlib.sha256(body.encode("utf-8")).hexdigest()
        entry = f"  - {name} {ver} [{spdx or '见原文'}]"
        if key not in groups:
            groups[key] = {"entries": [entry], "body": body}
        else:
            entries = groups[key]["entries"]
            assert isinstance(entries, list)
            entries.append(entry)

    parts = [
        "海湾播放器（Haiwan Player）Rust 依赖许可证与 NOTICE 原文汇总",
        "=" * 64,
        "本文件按 Cargo.lock 列出全部 crates.io 依赖（含传递依赖）的许可证与 NOTICE 原文，",
        "相同正文已合并列出以节省篇幅。本项目未修改任何 crates.io 依赖的源码。",
        "主程序与 libmpv/Slint 的许可说明见 LICENSE.txt 与 THIRD-PARTY-NOTICES.txt。",
        "",
    ]
    for idx, g in enumerate(groups.values(), 1):
        entries = g["entries"]
        assert isinstance(entries, list)
        parts.append("-" * 64)
        parts.append(f"[{idx}] 以下 {len(entries)} 项依赖共享同一许可文本：")
        parts.extend(entries)
        parts.append("-" * 64)
        parts.append(str(g["body"]))
        parts.append("")
    if missing:
        parts.append("-" * 64)
        parts.append(f"以下 {len(missing)} 项依赖未在本地 cargo 缓存中找到许可原文，请按下列链接查阅：")
        parts.extend(missing)
        parts.append("")
    return "\n".join(parts) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description="构建并打包海湾播放器绿色便携版")
    parser.add_argument("--no-zip", action="store_true", help="只生成 dist 目录，不打 zip 压缩包")
    parser.add_argument("--skip-build", action="store_true", help="跳过 cargo build，只打包已有 release 产物")
    args = parser.parse_args()

    os.chdir(ROOT)
    if not ROOT.as_posix().isascii():
        raise SystemExit(
            "项目路径含非 ASCII（如中文）字符，GNU ld/dlltool 无法处理。请将仓库移到纯英文路径下再构建。"
        )
    cargo, rustc = find_cargo()
    env = cargo_env(rustc)
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR") or (ROOT / "target"))
    if not target_dir.is_absolute():
        target_dir = ROOT / target_dir

    if not args.skip_build:
        print(f"> cargo build --release（cargo: {cargo}）", flush=True)
        rc = subprocess.run([str(cargo), "build", "--release", "-j", "2"], cwd=ROOT, env=env).returncode
        if rc != 0:
            print("cargo 构建失败", file=sys.stderr)
            return rc

    exe = target_dir / "release" / EXE_NAME
    src_dll = ROOT / "lib" / DLL_NAME
    if not exe.is_file():
        raise SystemExit(f"找不到编译产物：{exe}")
    if not src_dll.is_file():
        raise SystemExit(f"找不到 {src_dll}；请先运行 python scripts/fetch_mpv.py 下载 libmpv")

    ico = ROOT / "icons" / "01-hologram-neon.ico"
    embed_icon.embed(str(exe), str(ico))

    dist = ROOT / "dist"
    dist.mkdir(parents=True, exist_ok=True)
    out_exe = dist / EXE_NAME
    out_dll = dist / DLL_NAME
    shutil.copy2(exe, out_exe)
    shutil.copy2(src_dll, out_dll)
    license_path = ROOT / "LICENSE"
    if not license_path.is_file():
        raise SystemExit(f"找不到许可证文件：{license_path}")
    license_bytes = license_path.read_bytes()
    (dist / "LICENSE.txt").write_bytes(license_bytes)
    notice_path = ROOT / "NOTICE"
    notice_bytes = notice_path.read_bytes() if notice_path.is_file() else b""
    if notice_bytes:
        (dist / "NOTICE.txt").write_bytes(notice_bytes)

    notices_txt = third_party_notices()
    (dist / "THIRD-PARTY-NOTICES.txt").write_text(notices_txt, encoding="utf-8-sig")
    licenses_txt = third_party_license_bundle()
    (dist / "THIRD-PARTY-LICENSES.txt").write_text(licenses_txt, encoding="utf-8-sig")

    (dist / "README.txt").write_text(README_TXT, encoding="utf-8-sig")

    # 打包 zip（顶层带 haiwan-player/ 文件夹，用户解压后不散落文件，可直接上传 GitHub Releases）
    zip_path: Path | None = None
    if not args.no_zip:
        version = package_version()
        zip_path = dist / f"haiwan-player-{version}-windows-x86_64.zip"
        top = f"haiwan-player/{EXE_NAME}"
        with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
            zf.writestr("haiwan-player/", "")
            zf.write(out_exe, arcname=top)
            zf.write(out_dll, arcname=f"haiwan-player/{DLL_NAME}")
            zf.writestr("haiwan-player/README.txt", README_TXT.encode("utf-8-sig"))
            zf.writestr("haiwan-player/LICENSE.txt", license_bytes)
            if notice_bytes:
                zf.writestr("haiwan-player/NOTICE.txt", notice_bytes)
            zf.writestr("haiwan-player/THIRD-PARTY-NOTICES.txt", notices_txt.encode("utf-8-sig"))
            zf.writestr("haiwan-player/THIRD-PARTY-LICENSES.txt", licenses_txt.encode("utf-8-sig"))
        with zipfile.ZipFile(zip_path, "r") as zf:
            bad = zf.testzip()
            if bad:
                raise SystemExit(f"zip 校验失败：{bad}")

    print(f"Done: {out_exe.relative_to(ROOT)}")
    if zip_path:
        size_mb = zip_path.stat().st_size / 1024 / 1024
        print(f"Release zip: {zip_path.relative_to(ROOT)} ({size_mb:.1f} MiB)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
