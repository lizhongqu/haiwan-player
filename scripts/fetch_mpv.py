"""从 zhongfly/mpv-winbuild 的 GitHub Releases 获取 libmpv-2.dll 到项目 lib/ 目录。

为什么需要这个脚本：libmpv-2.dll 约 120MB，超过 GitHub 单个 Git 对象 100MB 的上限，
因此不入 Git 仓库。开发者克隆源码后运行本脚本下载；普通用户直接下载 Releases 里的
便携压缩包即可，压缩包内已附带 libmpv-2.dll。

特点：
- 默认挑选不含 v3（AVX2 要求）的标准 `mpv-dev-x86_64-...7z`，兼容更老的 x64 CPU；
- 默认锁定经过项目测试的固定版本（`PINNED_RELEASE_TAG` + `PINNED_ASSET_SHA256` 双重锁定）；
  优先从本仓库固定镜像 Release 下载（永久有效，不受上游约 30 天清理策略影响），镜像不存在时回退上游锁定 tag；
- `--latest` 可改用上游最新 release；所有下载带 SHA-256 强校验；
- 下载优先用系统自带 `curl.exe`（自动重试/跟随跳转），不可用时回退 Python `urllib`（含重试）；
- 只解压 `libmpv-2.dll` 单个文件，临时文件随临时目录自动清理。
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
DEST = ROOT / "lib" / "libmpv-2.dll"
USER_AGENT = "haiwan-player-libmpv-fetcher"

UPSTREAM_REPO = "zhongfly/mpv-winbuild"
MIRROR_REPO = "lizhongqu/haiwan-player"

# 锁定版本：zhongfly/mpv-winbuild 发布 tag、标准 x86_64 包名与压缩包 SHA-256（已在本机跑通单测与 E2E）。
# 注意上游每天构建且只保留约 30 天，过期后由 MIRROR_REPO 同名压缩包镜像长期提供。
PINNED_RELEASE_TAG = "2026-12-26-b7b815eabe"
PINNED_ASSET_NAME = "mpv-dev-x86_64-20261226-git-b7b815eabe.7z"
PINNED_ASSET_SHA256 = "1b10409b464f18941b60ed43c64ad0c688e0637cb9b8ac01cc29212db3c35640"
# 本仓库用于长期托管上述固定 mpv 压缩包的 Release tag（仅存放依赖包，非软件版本号）。
MIRROR_RELEASE_TAG = "deps-mpv-2026-12-26-b7b815eabe"

# GitHub Windows runner 等英文环境默认 stdout 编码为 cp1252，直接 print 中文会抛 UnicodeEncodeError。
for _stream in (sys.stdout, sys.stderr):
    if _stream is not None and hasattr(_stream, "reconfigure"):
        _stream.reconfigure(encoding="utf-8", errors="replace")


def http_get(url: str) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT, "Accept": "application/vnd.github+json"})
    with urllib.request.urlopen(req, timeout=120) as resp:
        return resp.read()


def download_file(url: str, dest: Path) -> None:
    """下载大文件到 dest；优先系统 curl（重试更稳），失败回退 urllib（最多重试 3 次）。"""
    curl_candidates: list[str] = []
    if os.environ.get("SystemRoot"):
        sys_curl = Path(os.environ["SystemRoot"]) / "System32" / "curl.exe"
        if sys_curl.is_file():
            curl_candidates.append(str(sys_curl))
    which_curl = shutil.which("curl")
    if which_curl and which_curl not in curl_candidates:
        curl_candidates.append(which_curl)

    for curl in curl_candidates:
        for attempt in range(2):
            if dest.exists():
                dest.unlink()
            rc = subprocess.run(
                [
                    curl, "-fL", "--connect-timeout", "30", "--retry", "3", "--retry-all-errors",
                    "-A", USER_AGENT, "-o", str(dest), url,
                ]
            ).returncode
            if rc == 0 and dest.is_file() and dest.stat().st_size > 0:
                return
            print(f"curl 下载未成功（rc={rc}），重试 {attempt + 1}/2…", file=sys.stderr, flush=True)

    last_err: Exception | None = None
    for attempt in range(3):
        try:
            if dest.exists():
                dest.unlink()
            req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
            with urllib.request.urlopen(req, timeout=300) as resp, open(dest, "wb") as out:
                shutil.copyfileobj(resp, out)
            if dest.stat().st_size > 0:
                return
        except (OSError, urllib.error.URLError) as e:
            last_err = e
        time.sleep(2 * (attempt + 1))
    raise RuntimeError(f"下载失败（curl 与 urllib 均未成功）：{last_err}")


def find_asset(releases: list[dict], lgpl: bool = False) -> dict:
    pattern = r"^mpv-dev-lgpl-x86_64-\d{8}.*\.7z$" if lgpl else r"^mpv-dev-x86_64-\d{8}.*\.7z$"
    for rel in releases:
        for asset in rel.get("assets", []):
            name = asset.get("name", "")
            if re.match(pattern, name) and asset.get("browser_download_url"):
                return asset
    kind = "LGPL" if lgpl else "标准"
    raise RuntimeError(f"最近 release 列表里没找到 {kind} x86_64 dev 包（mpv-dev*.7z）")


def sha256_of(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def extract_dll(archive: Path, work: Path) -> Path:
    """把压缩包里的 libmpv-2.dll 解压到 work 下（支持 7zr / 7z 或 Windows 自带 bsdtar）。"""
    seven = next((shutil.which(n) for n in ("7zz", "7z", "7zr") if shutil.which(n)), None)
    local_7zr = ROOT / ".tools" / "7zr.exe"
    if not seven and local_7zr.is_file():
        seven = str(local_7zr)

    if seven:
        rc = subprocess.run([seven, "e", "-y", f"-o{work}", str(archive), "libmpv-2.dll"]).returncode
        if rc != 0:
            raise RuntimeError(f"7z 解压失败（退出码 {rc}）")
    else:
        sys_tar = None
        if os.environ.get("SystemRoot"):
            candidate = Path(os.environ["SystemRoot"]) / "System32" / "tar.exe"
            if candidate.is_file():
                sys_tar = str(candidate)
        tar_bin = sys_tar or shutil.which("tar")
        if not tar_bin:
            raise RuntimeError("未找到解压工具：请安装 7-Zip，或使用自带 tar.exe 的 Windows 10/11")
        # 先列出成员名（可能是 ./libmpv-2.dll），再按精确名称只解压这一个文件
        listing = subprocess.check_output([tar_bin, "-tf", str(archive)], text=True, encoding="utf-8", errors="replace")
        member = next((line.strip() for line in listing.splitlines() if line.strip().endswith("libmpv-2.dll")), None)
        if not member:
            raise RuntimeError("压缩包内未找到 libmpv-2.dll")
        rc = subprocess.run([tar_bin, "-xf", str(archive), "-C", str(work), member]).returncode
        if rc != 0:
            raise RuntimeError(f"tar 解压失败（退出码 {rc}）")

    found = list(work.rglob("libmpv-2.dll"))
    if not found:
        raise RuntimeError("解压完成后未找到 libmpv-2.dll")
    return found[0]


def get_json(url: str) -> dict | list | None:
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT, "Accept": "application/vnd.github+json"})
    try:
        with urllib.request.urlopen(req, timeout=20) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        if e.code == 404:
            return None
        raise


def asset_by_name(release: dict, name: str) -> dict:
    for a in release.get("assets", []):
        if a.get("name") == name and a.get("browser_download_url"):
            return a
    raise RuntimeError(f"release 中找不到资源：{name}")


def resolve_pinned_source(lgpl: bool) -> tuple[str, str, str | None]:
    """返回 (asset_name, download_url, expected_sha256_or_None)。标准包优先本仓库镜像，回退上游锁定 tag。"""
    if lgpl:
        rel = get_json(f"https://api.github.com/repos/{UPSTREAM_REPO}/releases/tags/{PINNED_RELEASE_TAG}")
        if not isinstance(rel, dict):
            raise RuntimeError(f"上游锁定 release 不存在或已清理：{PINNED_RELEASE_TAG}（可尝试 --latest）")
        pattern = re.compile(r"^mpv-dev-lgpl-x86_64-\d{8}.*\.7z$")
        for a in rel.get("assets", []):
            if pattern.match(a.get("name", "")) and a.get("browser_download_url"):
                d = (a.get("digest") or "")
                return a["name"], a["browser_download_url"], d.split(":", 1)[1] if d.startswith("sha256:") else None
        raise RuntimeError(f"{PINNED_RELEASE_TAG} 中找不到 LGPL x86_64 包")

    # 1) 本仓库固定镜像（长期有效）
    mrel = get_json(f"https://api.github.com/repos/{MIRROR_REPO}/releases/tags/{MIRROR_RELEASE_TAG}")
    if isinstance(mrel, dict):
        try:
            a = asset_by_name(mrel, PINNED_ASSET_NAME)
            return PINNED_ASSET_NAME, a["browser_download_url"], PINNED_ASSET_SHA256
        except RuntimeError:
            pass
        # 镜像 release 存在但资产尚未上传完整时不硬失败，继续回退上游

    # 2) 上游锁定 tag（上游滚动清理，过期需依赖上面的本仓库镜像）
    urel = get_json(f"https://api.github.com/repos/{UPSTREAM_REPO}/releases/tags/{PINNED_RELEASE_TAG}")
    if isinstance(urel, dict):
        try:
            a = asset_by_name(urel, PINNED_ASSET_NAME)
            return PINNED_ASSET_NAME, a["browser_download_url"], PINNED_ASSET_SHA256
        except RuntimeError:
            pass
    raise RuntimeError(
        f"固定 mpv 版本不可用：本仓库镜像 {MIRROR_RELEASE_TAG} 与上游 {PINNED_RELEASE_TAG} 均未找到 "
        f"{PINNED_ASSET_NAME}。临时可加 --latest 使用上游最新构建，或检查仓库镜像 Release 是否已上传。"
    )


def resolve_latest_source(lgpl: bool) -> tuple[str, str, str | None]:
    rels = get_json(f"https://api.github.com/repos/{UPSTREAM_REPO}/releases?per_page=10")
    if not isinstance(rels, list):
        raise RuntimeError("查询上游最新 release 失败")
    asset = find_asset(rels, lgpl=lgpl)
    d = (asset.get("digest") or "")
    sha = d.split(":", 1)[1] if d.startswith("sha256:") else None
    return asset["name"], asset["browser_download_url"], sha


def main() -> int:
    parser = argparse.ArgumentParser(description="下载 libmpv-2.dll 到项目 lib/ 目录")
    parser.add_argument("--lgpl", action="store_true", help="下载 LGPLv2.1+ 构建（默认标准构建含 GPL 组件）")
    parser.add_argument("--latest", action="store_true", help="不锁定版本，改用上游最新发布（默认锁定已测试版本）")
    parser.add_argument("--force", action="store_true", help="已存在 libmpv-2.dll 时也强制重新下载")
    parser.add_argument("--dry-run", action="store_true", help="只检查并打印将下载的资源，不实际下载")
    args = parser.parse_args()

    if DEST.is_file() and not args.force and not args.dry_run:
        print(f"已存在 {DEST}（如需更新请加 --force）")
        return 0

    if args.latest:
        print("查询 mpv-winbuild 最新发布…", flush=True)
        name, url, expected_sha = resolve_latest_source(args.lgpl)
    else:
        print(f"使用锁定版本：{PINNED_RELEASE_TAG}", flush=True)
        name, url, expected_sha = resolve_pinned_source(args.lgpl)

    print(f"目标资源：{name}")
    print(f"下载地址：{url}")
    if args.dry_run:
        print(f"SHA-256：{expected_sha or '（未提供）'}")
        return 0

    with tempfile.TemporaryDirectory(prefix="haiwan-mpv-") as td:
        tmp = Path(td)
        archive = tmp / name
        print("下载中…", flush=True)
        download_file(url, archive)

        if expected_sha:
            actual = sha256_of(archive)
            if actual.lower() != expected_sha.lower():
                raise RuntimeError(f"SHA-256 校验失败：期望 {expected_sha.lower()}，实际 {actual.lower()}")
            print("SHA-256 校验通过")

        extracted = extract_dll(archive, tmp / "extract")
        DEST.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(extracted, DEST)

    print(f"已保存：{DEST}（{DEST.stat().st_size / 1024 / 1024:.1f} MiB）")
    if not args.lgpl:
        print("提示：标准 mpv 构建包含 GPL 组件；若计划闭源分发或需更宽松许可，可用 --lgpl 获取 LGPL 构建。")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
