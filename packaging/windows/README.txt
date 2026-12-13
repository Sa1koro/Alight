栖光 Alight 阶段 0 原型（只读）

1. 安装 ExifTool 和 FFmpeg（任选一种方式）：
   - winget install OliverBetz.ExifTool
     winget install Gyan.FFmpeg
   - 或者把 exiftool.exe（含 exiftool_files 文件夹）和 ffmpeg.exe 放进本目录下的 tools 文件夹。
2. 双击 start.bat，浏览器会打开 http://127.0.0.1:7878
3. 在「素材文件夹」里添加硬盘上的文件夹，点「扫描全部」。

这个版本只读取你的硬盘，不会移动、改名或删除任何文件。
数据库和缩略图默认在本文件夹的 library-data 里，删掉它就等于删除整个索引。
嫌 C 盘空间紧张，可以在「设置 → 数据存储位置」里迁移到别的盘，重启后生效；升级新版本时直接覆盖程序文件即可，library-data 和 alight.json 会保留并自动升级。

AI 素材包（可选）：
选中照片后点「发送给 AI」，写下当时的故事，让 AI 写多平台文案、回忆录或了解你的画像。
在「AI 素材包 → 连接与隐私」里可以：接本机的 Ollama / LM Studio 或云端模型；开启 MCP 让 Claude 等 AI 应用读取素材包；
导出到 Obsidian。默认什么都不会发出去，交给 AI 的内容（位置精度、文件名、预览图）也在那里设置。详见 docs/ai.md。
