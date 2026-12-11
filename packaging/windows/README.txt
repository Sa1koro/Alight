栖光 Alight 阶段 0 原型（只读）

1. 安装 ExifTool 和 FFmpeg（任选一种方式）：
   - winget install OliverBetz.ExifTool
     winget install Gyan.FFmpeg
   - 或者把 exiftool.exe（含 exiftool_files 文件夹）和 ffmpeg.exe 放进本目录下的 tools 文件夹。
2. 双击 start.bat，浏览器会打开 http://127.0.0.1:7878
3. 在「素材文件夹」里添加硬盘上的文件夹，点「扫描全部」。

这个版本只读取你的硬盘，不会移动、改名或删除任何文件。
数据库和缩略图在 library-data 文件夹里，删掉它就等于删除整个索引。
