# 栖光 Alight

Windows 原生的媒体素材库：**就地索引**多块 NTFS 硬盘上的照片、视频、RAW、LivePhoto、Insta360 素材，
默认按拍摄时间和地点浏览（Immich 风格），用标签和合集整理（Eagle 风格），本地 GPU AI 分析，
跨盘查重，并能安全、可撤销地把文件整理到真实的 Windows 文件夹里。

设计文档：[栖光 Alight 设计方案 v0.1](https://claude.ai/artifact/1o2wdATeRvb2Wbxz6kR6oq)

## 当前状态：阶段 0 原型（只读）

- 添加任意硬盘文件夹，扫描后建立索引；文件留在原处，不复制、不移动、不修改
- 用卷 GUID 识别硬盘，盘符变化不影响；硬盘拔掉后素材显示为「离线」
- ExifTool 读取完整元数据；拍摄时间按 EXIF → 视频元数据 → Takeout 旁车 → 文件名 → 修改时间 推断，并记录来源
- 自动组合 LivePhoto（HEIC/JPG + MOV）、RAW + JPG、Insta360（INSV + LRV、INSP + DNG）、XMP/AAE/JSON 旁车
- 缩略图：常见图片直接解码，RAW/HEIC 用内嵌预览或 FFmpeg，视频抽帧
- 跨盘查找内容完全相同的文件（大小 → 快速哈希 → BLAKE3）
- 网页界面：时间轴、详情与全部元数据、地图、重复文件、素材文件夹管理

**还没有任何写磁盘的功能。** 清理和移动会在阶段 1 通过「计划 → 确认 → 带日志执行 → 可撤销」实现。

## AI 素材包、MCP 与 Obsidian

选中照片加上自己的说明，交给 AI 写多平台文案、回忆录片段或用户画像；通过 MCP 开放给 Claude 等 AI 应用；导出到 Obsidian。默认关闭，隐私可控。见 [docs/ai.md](docs/ai.md)。

## 在 Windows 上运行

从 GitHub Actions 的 `Alight-windows` 构建产物下载，解压后看里面的 `README.txt`。
需要 [ExifTool](https://exiftool.org/) 和 [FFmpeg](https://ffmpeg.org/)（`winget install OliverBetz.ExifTool Gyan.FFmpeg`，
或放进 `tools\` 文件夹）。

## 开发

```bash
# 后台（默认 http://127.0.0.1:7878，库目录 ./library-data）
cargo run -p alight-server -- --library library-data

# 前端开发服务器（把 /api 代理到后台）
pnpm -C web install
pnpm -C web dev

# 构建前端后由后台直接提供页面
pnpm -C web build

# 测试
cargo test --workspace
pnpm -C web check

# 生成一套合成测试素材（需要 ffmpeg 和 exiftool）
scripts/make-samples.sh samples
```

目录结构：

| 路径 | 内容 |
| --- | --- |
| `crates/alight-core` | 索引核心：卷识别、扫描、ExifTool、日期推断、分组、缩略图、查重、SQLite |
| `crates/alight-server` | axum 后台服务和 JSON API |
| `web` | SvelteKit 前端 |
| `scripts` | 开发辅助脚本 |
| `packaging/windows` | Windows 打包文件 |
