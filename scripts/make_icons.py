"""把原始生成图整理成标准圆角透明 PNG 与多尺寸 ICO，输出到 icons/ 目录。

用法：python scripts/make_icons.py [--src icons/raw] [--out icons]
原始大图不随源码仓库分发；需要重制图标准图标时用 --src 指定包含下列原图的目录即可。
"""
from __future__ import annotations

import argparse
import io
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[1]

# 原始文件名、输出文件名前缀、展示名、外圈背景裁切比例、圆角比例
SETS = [
    ("neon_hud.png", "01-hologram-neon", "全息霓虹", 0.043, 0.20),
    ("titanium_blade.png", "02-titanium-blade", "钛银光刃", 0.043, 0.20),
    ("orbit_energy.png", "03-orbit-energy", "星环能量", 0.043, 0.20),
]


def rounded_mask(size: int, radius_ratio: float) -> Image.Image:
    m = Image.new("L", (size, size), 0)
    ImageDraw.Draw(m).rounded_rectangle(
        [0, 0, size - 1, size - 1], radius=int(size * radius_ratio), fill=255
    )
    return m


def make_ico(png_sizes: list[tuple[int, bytes]]) -> bytes:
    """手动拼装 ICO（支持 256 的 PNG 压缩条目），保证各尺寸准确。"""
    entries = []
    blobs = []
    offset = 6 + 16 * len(png_sizes)
    for size, buf in png_sizes:
        dim = 0 if size >= 256 else size
        entries.append(
            bytes([dim, dim, 0, 0])
            + (1).to_bytes(2, "little")
            + (32).to_bytes(2, "little")
            + len(buf).to_bytes(4, "little")
            + offset.to_bytes(4, "little")
        )
        blobs.append(buf)
        offset += len(buf)
    return (
        b"\x00\x00\x01\x00"
        + len(png_sizes).to_bytes(2, "little")
        + b"".join(entries)
        + b"".join(blobs)
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--src", type=Path, default=ROOT / "icons" / "raw", help="原始图片目录")
    parser.add_argument("--out", type=Path, default=ROOT / "icons", help="输出目录")
    args = parser.parse_args()

    src_dir = args.src if args.src.is_absolute() else (ROOT / args.src)
    out_dir = args.out if args.out.is_absolute() else (ROOT / args.out)
    out_dir.mkdir(parents=True, exist_ok=True)

    for src_name, out_name, label, inset, radius in SETS:
        src_path = src_dir / src_name
        if not src_path.is_file():
            raise SystemExit(f"找不到原图 {src_path}；请把原图放入该目录或用 --src 指定路径。")
        im = Image.open(src_path).convert("RGBA")
        w, h = im.size
        cx, cy = int(w * inset), int(h * inset)
        side_w, side_h = w - 2 * cx, h - 2 * cy
        im = im.crop((cx, cy, cx + side_w, cy + side_h))

        master = im.resize((1024, 1024), Image.Resampling.LANCZOS)
        master.putalpha(rounded_mask(1024, radius))
        master.save(out_dir / f"{out_name}.png")
        master.resize((512, 512), Image.Resampling.LANCZOS).save(out_dir / f"{out_name}-512.png")

        ico_items = []
        for sz in (16, 24, 32, 48, 64, 128, 256):
            buf = io.BytesIO()
            master.resize((sz, sz), Image.Resampling.LANCZOS).save(buf, format="PNG")
            ico_items.append((sz, buf.getvalue()))
        (out_dir / f"{out_name}.ico").write_bytes(make_ico(ico_items))
        print(f"saved {out_name} ({label})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
