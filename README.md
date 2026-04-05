# Bilibili Downloader

一个零依赖的本地下载器，直接解析 Bilibili 视频页里的 `window.__INITIAL_STATE__` 和 `window.__playinfo__`，列出网页播放器实际使用的 DASH 视频流与音频流，并通过本地 Node 服务代理下载。

## 功能

- 输入 Bilibili 视频链接、`BV` 号或 `av` 号
- 解析标题、封面、UP 主、清晰度档位
- 列出多个视频编码流和音频流
- 提供本地代理下载，自动补 `Referer`
- 一键抓取视频流和音频流并在服务端合并成 `mp4`
- 展示每条视频流、音频流的真实文件大小
- 保留 `ffmpeg` 手动合并命令作为备用
- 可配合 Chrome 扩展自动同步当前浏览器里的 Bilibili Cookie

## 运行

```bash
cd /Users/sunhuanyu/code/bilibili-downloader
node server.js
```

然后打开 `http://localhost:4321`。

## 自动同步 Cookie

如果不想手动复制 Cookie，可以加载项目自带的 Chrome 扩展：

1. 打开 `chrome://extensions`
2. 打开“开发者模式”
3. 选择“加载已解压的扩展程序”
4. 选择目录 `/Users/sunhuanyu/code/bilibili-downloader/extension`
5. 保持当前 Chrome 已登录 Bilibili
6. 回到下载器页面，点击“从扩展同步 Cookie”

## 说明

- 当前实现针对网页端公开可播放视频。
- 默认推荐直接使用页面里的“下载 MP4”。
- “下载原始流”仍然保留，适合你自己做封装或调试。
- 如果你选择下载原始流，再用 `ffmpeg` 手动合并：

```bash
ffmpeg -i video.m4s -i audio.m4s -c copy output.mp4
```
