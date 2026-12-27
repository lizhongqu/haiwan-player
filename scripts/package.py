"""一键构建并打包绿色便携版（不写死任何本机绝对路径）。

产物：
- dist/haiwan-player.exe          可直接双击运行的程序
- dist/libmpv-2.dll               随附的 libmpv 内核
- dist/LICENSE.txt                GPL-3.0 许可证全文（对应仓库 LICENSE）
- dist/THIRD-PARTY-NOTICES.txt    第三方开源组件许可与源码获取说明
- dist/haiwan-player-<version>-windows-x86_64.zip
                                  可直接上传 GitHub Releases 的解压即用压缩包

所有路径均从脚本位置（项目根目录）或 `cargo metadata` 动态推导；找不到 libmpv-2.dll 时
先运行 `python scripts/fetch_mpv.py` 获取。
"""
from __future__ import annotations

import argparse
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
   - cache/              磁力链接下载缓存（停止播放后自动清理）
   - screenshots/        截图保存目录
3. 常用快捷键：空格 播放/暂停，方向键 快退快进/音量，F 全屏，B 音轨，C 字幕，
   A 画面比例，R 循环模式，N AB 循环，S 截图，L 播放列表，鼠标右键 更多菜单，? 快捷键帮助。
4. 磁力功能仅供播放你有权访问的内容，请遵守版权法规。BT 下载时会向其他节点上传分片，
   公网 IP 对做种节点可见，详情见仓库 README.md「磁力功能说明与免责声明」。
5. 本软件以 GPL-3.0-only 开源发布（见 LICENSE.txt），完整源代码与使用说明：
   https://github.com/lizhongqu/haiwan-player
   第三方组件许可说明见 THIRD-PARTY-NOTICES.txt。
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
"""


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

    notices_txt = third_party_notices()
    (dist / "THIRD-PARTY-NOTICES.txt").write_text(notices_txt, encoding="utf-8-sig")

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
            zf.writestr("haiwan-player/THIRD-PARTY-NOTICES.txt", notices_txt.encode("utf-8-sig"))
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
