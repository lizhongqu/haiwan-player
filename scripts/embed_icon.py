"""把 ICO 文件作为图标资源嵌入 Windows exe（不依赖外部 rc/windres 工具）。

用法：python scripts/embed_icon.py <目标exe> <图标.ico> [组图标ID，默认1]
会同时更新 exe 内 RT_ICON(3) 与 RT_GROUP_ICON(14) 资源。
"""
import ctypes
import struct
import sys

RT_ICON = 3
RT_GROUP_ICON = 14
LANG_NEUTRAL = 0x0409  # MAKELANGID(LANG_NEUTRAL, SUBLANG_NEUTRAL)


def parse_ico(data: bytes):
    reserved, ico_type, count = struct.unpack_from("<HHH", data, 0)
    if reserved != 0 or ico_type != 1 or count == 0:
        raise ValueError("不是有效的 ICO 文件")
    entries = []
    blobs = []
    for i in range(count):
        w, h, colors, res, planes, bpp, size, offset = struct.unpack_from("<BBBBHHII", data, 6 + i * 16)
        entries.append((w, h, colors, res, planes, bpp, size))
        blobs.append(data[offset:offset + size])
    return entries, blobs


def embed(exe_path: str, ico_path: str, group_id: int = 1):
    with open(ico_path, "rb") as f:
        data = f.read()
    entries, blobs = parse_ico(data)

    k32 = ctypes.windll.kernel32
    k32.BeginUpdateResourceW.argtypes = [ctypes.c_wchar_p, ctypes.c_bool]
    k32.BeginUpdateResourceW.restype = ctypes.c_void_p
    k32.UpdateResourceW.argtypes = [
        ctypes.c_void_p,
        ctypes.c_void_p,  # lpType：整数资源类型用 MAKEINTRESOURCE 方式传值
        ctypes.c_void_p,  # lpName：整数资源 ID
        ctypes.c_ushort,
        ctypes.c_void_p,
        ctypes.c_uint32,
    ]
    k32.UpdateResourceW.restype = ctypes.c_bool
    k32.EndUpdateResourceW.argtypes = [ctypes.c_void_p, ctypes.c_bool]
    k32.EndUpdateResourceW.restype = ctypes.c_bool

    handle = k32.BeginUpdateResourceW(exe_path, False)
    if not handle:
        raise OSError(ctypes.get_last_error(), "BeginUpdateResourceW 失败")

    # GRPICONDIR：type(2) + count(2)，后跟 count 个 GRPICONDIRENTRY（14 字节）
    grp = struct.pack("<HHH", 0, 1, len(entries))
    for i, (w, h, colors, res, planes, bpp, size) in enumerate(entries):
        icon_id = i + 1
        buf = ctypes.create_string_buffer(blobs[i], len(blobs[i]))
        if not k32.UpdateResourceW(handle, ctypes.c_void_p(RT_ICON), ctypes.c_void_p(icon_id), LANG_NEUTRAL, buf, len(blobs[i])):
            k32.EndUpdateResourceW(handle, True)
            raise OSError(ctypes.get_last_error(), f"写入 RT_ICON #{icon_id} 失败")
        grp += bytes([w, h, colors, res]) + struct.pack("<HHIH", planes, bpp, size, icon_id)

    gbuf = ctypes.create_string_buffer(grp, len(grp))
    if not k32.UpdateResourceW(handle, ctypes.c_void_p(RT_GROUP_ICON), ctypes.c_void_p(group_id), LANG_NEUTRAL, gbuf, len(grp)):
        k32.EndUpdateResourceW(handle, True)
        raise OSError(ctypes.get_last_error(), "写入 RT_GROUP_ICON 失败")

    if not k32.EndUpdateResourceW(handle, False):
        raise OSError(ctypes.get_last_error(), "EndUpdateResourceW 提交失败")
    print(f"已嵌入图标：{ico_path} -> {exe_path}（{len(entries)} 个尺寸，组 ID={group_id}）")


if __name__ == "__main__":
    if len(sys.argv) < 3:
        print(__doc__)
        sys.exit(1)
    embed(sys.argv[1], sys.argv[2], int(sys.argv[3]) if len(sys.argv) > 3 else 1)
