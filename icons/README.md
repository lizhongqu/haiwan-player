# 海湾播放器应用图标库

三套科幻风图标均含：**圆角透明原图（1024×1024 PNG）**、**预览图（512×512 PNG）**、**多尺寸图标（.ico，16~256）**。

| 序号 | 名称 | 主文件 | 特点 |
|---|---|---|---|
| 01 | 全息霓虹 | `01-hologram-neon.*` | 青色霓虹播放三角 + 全息 HUD 刻度圆环（**当前项目采用**） |
| 02 | 钛银光刃 | `02-titanium-blade.*` | 钛金属拉丝 + 冰蓝光刃金属播放键 |
| 03 | 星环能量 | `03-orbit-energy.*` | 紫蓝星云 + 水晶播放键 + 环绕星环 |

## 更换 / 重新嵌入图标

正常打包无需手动执行：`python scripts/package.py`（或 `build.bat`）会自动把 `icons/01-hologram-neon.ico` 嵌入到 `dist/haiwan-player.exe`。

如需单独给指定 exe 换图标，在项目根目录执行：

```bat
python scripts\embed_icon.py "target\release\haiwan-player.exe" "icons\02-titanium-blade.ico"
```

（把 `.ico` 换成其它图标文件即可换图标；窗口内标题栏图标在 `src/main.rs` 中按组资源 ID=1 加载。）

重新生成三套标准圆角透明图标：把原始大图放进 `icons/raw/` 后运行 `python scripts/make_icons.py`（原始大图不随源码仓库分发）。

## 授权

三套图标均为本项目原创设计，随本项目一并以 **GPL-3.0-only** 授权（见仓库根目录 `LICENSE`）；原始设计大图不随源码仓库分发。
