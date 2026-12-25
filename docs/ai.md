# 栖光 AI 接口：素材包、MCP、Obsidian

栖光本身不内置云端 AI，也不会主动把任何东西发出去。它提供三种方式把你挑选的照片交给 AI：

1. **栖光直接调用模型**（设置里填一个 OpenAI 兼容接口或 Anthropic Claude）。本机的 Ollama / LM Studio 完全离线。
2. **MCP**：Claude Desktop、Claude Code、Cursor、Cherry Studio 等 AI 应用连接栖光，自己读取素材包、检索照片、把结果存回来。
3. **复制提示词 / 分享**：复制一段完整的 Markdown 提示词，配合预览图粘贴到任何聊天应用；手机和 Windows 上可以直接“分享给 AI App”。

## 素材包（story）

在时间轴、文件夹或地图里选中照片，点“发送给 AI”，写下当时的故事，选一个任务：

| 任务 | 产出 |
|---|---|
| 多平台分发文案 | 小红书、朋友圈、微博、抖音/视频号脚本、Instagram、X、博客，各写一版，并给出配图顺序 |
| 回忆录片段 | 一段第一人称回忆，标出配图位置，最后提几个帮你补全回忆的问题 |
| 用户画像 | 从照片推断出的兴趣、常去地点、器材和习惯，逐条可记住的事实 |
| 自由提问 | 只用你的说明 |

每张照片还可以单独写一句说明。生成的结果、从其他 AI 粘贴回来的回复都存在素材包里。

## 隐私

“AI 素材包 → 连接与隐私”控制交给 AI 的内容：位置精度（默认约 1 公里）、是否包含文件夹和文件名、设备参数、是否附预览图及尺寸。
预览图是缓存里的 JPEG（默认长边 1024 px），原文件不会被读出去，也不会被修改。

## MCP

默认关闭。开启后服务地址是 `http://127.0.0.1:7878/mcp`（Streamable HTTP，需带 `Authorization: Bearer <令牌>`），
只接受来自本机页面的 Origin。令牌和各客户端的配置在设置页里可以直接复制。

只支持启动本地命令的客户端（如 Claude Desktop）用 stdio 桥：

```json
{ "mcpServers": { "alight": { "command": "C:\\Alight\\alight-server.exe", "args": ["mcp", "--url", "http://127.0.0.1:7878", "--token", "<令牌>"] } } }
```

`alight-server mcp` 只是把 stdin/stdout 的 JSON-RPC 转发给正在运行的栖光，所以栖光要先启动。

工具：

| 工具 | 作用 |
|---|---|
| `list_stories` | 列出素材包 |
| `get_story` | 素材包的说明、逐张元数据、预览图和之前的结果 |
| `search_assets` | 按日期、类型、设备、坐标附近、标签、相册、地名、文件名、收藏检索 |
| `get_assets` | 指定素材的元数据和预览图 |
| `library_overview` | 每年数量、每年设备、常拍地点、最大的“事件”（连续拍摄的日子），用于人生脉络 |
| `list_memories` | AI 记住的用户画像 |
| `create_story` | 用检索结果新建素材包 |
| `save_output` | 把写好的文案、回忆录存回栖光 |
| `remember` | 记住一条关于用户的事实（用户可在“画像与脉络”里改删） |
| `tag_assets` | 给素材加标签（标记为 AI 标签） |
| `export_to_obsidian` | 导出素材包到 Obsidian |

写入类工具可以在设置里一键关闭，它们只改栖光的数据库和 Obsidian 库，不碰素材文件。
还提供 4 个 prompt（`alight_social`、`alight_memoir`、`alight_profile`、`alight_free`），在 Claude Desktop 里可以从“+”菜单直接选用。

## Obsidian

设置 Obsidian 库文件夹后，素材包会写成 `<库>/栖光/<日期> <标题>.md`：

- 属性：`date`、`date_end`、`location`（Map View 插件可用）、`cameras`、`tags: [栖光, 栖光/<任务>]`
- 正文：你的说明、AI 结果、逐张元数据和预览图（`栖光/attachments/alight-<id>.jpg`）
- `栖光 时间线.md`：所有导出过的素材包按年份排列，以及“关于我”的画像条目

重新导出只替换 `<!-- alight:begin -->` 和 `<!-- alight:end -->` 之间的内容，你在笔记里另外写的文字会保留。
Obsidian 库不能放在素材文件夹里面（栖光不往素材文件夹写文件）。

## HTTP 接口（栖光网页自己用的）

`/api/ai/settings`、`/api/ai/stories[/{id}[/prompt|/generate|/outputs|/obsidian]]`、`/api/ai/outputs/{id}`、
`/api/ai/memories[/{id}]`、`/api/ai/overview`、`/api/ai/assets/{id}/image?edge=`。
