# 栖光 Alight

Windows 原生的媒体素材库：**就地索引**多块 NTFS 硬盘上的照片、视频、RAW、LivePhoto、Insta360 素材，
默认按拍摄时间和地点浏览（Immich 风格），用标签和合集整理（Eagle 风格），本地 GPU AI 分析，
跨盘查重，并能安全、可撤销地把文件整理到真实的 Windows 文件夹里。

设计文档：[栖光 Alight 设计方案 v0.1](https://claude.ai/artifact/1o2wdATeRvb2Wbxz6kR6oq)

## 当前状态：可日常使用

浏览和索引（只读，产物只写进资料库文件夹）：

- 添加任意硬盘文件夹，扫描后建立索引；文件留在原处。再次扫描只处理新增和变化的文件，OneDrive 等仅云端的占位文件不会被读取
- 用卷 GUID 识别硬盘，盘符变化不影响；硬盘拔掉后素材显示为「离线」
- ExifTool 读取完整元数据；拍摄时间按 EXIF → 视频元数据 → Takeout 旁车 → 文件名 → 修改时间 推断，并记录来源
- 自动组合 LivePhoto（HEIC/JPG + MOV）、RAW + JPG、Insta360（INSV + LRV、INSP + DNG）、XMP/AAE/JSON 旁车
- 缩略图和预览：常见图片直接解码，RAW 用内嵌预览，HEIC/JXL 和视频抽帧用 FFmpeg（iPhone 的 HEIC 需要较新的 FFmpeg）
- 视频播放：浏览器放不了的格式在第一次播放时转封装或转成 H.264，结果缓存在资料库文件夹；可选显卡编码
- 时间轴、文件夹视图、地图（按缩放聚合，点开看当地的照片），按相机、时间、标签、合集、评分等筛选
- 标签、合集、评分、备注；不想看到的素材可以隐藏；可以导入 Eagle 资料库的标签
- 跨盘查找内容完全相同的文件（大小 → 快速哈希 → BLAKE3）
- 照片信息栏里有小地图和地名；可以按国家、城市浏览和筛选。地名在本机离线查找，坐标不会发到网上
- 360° 照片和视频可以拖动环视、缩放到小行星视角：影石的 INSP / INSV / LRV 原片在浏览器里实时拼接，导出的全景图也支持
- 旋转、拉直、镜像和裁剪照片：只记在素材库里，原文件不变，随时恢复；缩略图、大图和 AI 预览跟着变，也能下载修改后的图片
- 幻灯片播放（照片渐变切换，视频播完再走，可随机），「最近添加」页面，时间轴按日期跳转（<kbd>D</kbd> / <kbd>M</kbd> / <kbd>Y</kbd> / <kbd>G</kbd>）
- 拍摄时间和位置可以单张或批量修改（相机时钟不准、照片没有 GPS）；修改只存在图库里，不写进照片文件，随时可以恢复
- 搜索框同时查找地点、标签、相册、备注、相机型号、文件名和路径，多个词用空格隔开
- 地图瓦片由后台代取并缓存，可设置代理，也可以用离线地图包（栅格 MBTiles）

会改动素材文件夹的操作只有下面这些，全部走「计划 → 确认 → 带日志执行」：

- 那年今日：时间轴顶部显示往年今天的照片，可以播放；当天没有就看前后三天
- 探索页：人物、地点、事物、类型、年份、收藏和最近添加的入口
- 智能识别（默认关闭，在「素材与设置」里分别开启，全部在本机运行，照片不上传）：
  - 智能搜索：用一句话找照片，例如“海边的狗”，也能找相似的照片
  - 人物：把同一个人的脸归到一起，可以命名、合并、隐藏、改正，也能按人筛选
  - 图中文字：截图、路牌、文档里的文字可以搜索和复制
  - 第一次开启时下载模型到库目录；Windows 上用 DirectML 调用显卡，没有合适的显卡就用处理器
- 删除素材：整套文件（RAW、实况视频、旁车）移进隔离区，可撤销
- 清理重复文件：移进所在素材文件夹里的隔离区（`.alight-quarantine`），可撤销
- 移动到真实的 Windows 文件夹：同盘直接移动；跨盘先复制并校验，原文件留在隔离区，可撤销
- 清空隔离区：唯一会永久删除文件的功能。先列出每个文件和大小，需要明确确认；默认只删除确认别处还有一份的文件，不能撤销

还没做：桌面壳（Tauri）。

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
| `crates/alight-ml` | 本地 AI 模型（ONNX Runtime）：图片搜索、人脸、文字识别 |
| `crates/alight-core` | 核心：卷识别、扫描、ExifTool、日期推断、分组、缩略图、转码、查重、文件操作（`ops`）、SQLite |
| `crates/alight-server` | axum 后台服务和 JSON API |
| `web` | SvelteKit 前端 |
| `scripts` | 开发辅助脚本 |
| `packaging/windows` | Windows 打包文件 |

## 地名数据

内置地名（`crates/alight-core/data/places.tsv.gz`）由 `scripts/build-places.py` 生成，来源：
[GeoNames](https://www.geonames.org/)（CC BY 4.0）、[Natural Earth](https://www.naturalearthdata.com/)（公有领域）、
[Unicode CLDR](https://cldr.unicode.org/)（Unicode License）、[china-division](https://github.com/modood/Administrative-divisions-of-China)（MIT）。
按最近的已知地点取名，边界附近可能差一个区。
