# Video Downloader

一个仅保留桌面版的 Bilibili / YouTube 下载器。

## 运行

```bash
cargo run --manifest-path src-tauri/Cargo.toml
```

打包：

```bash
cargo build --manifest-path src-tauri/Cargo.toml --release
```

## CI

仓库自带 GitHub Actions 工作流：

- macOS 上执行 `cargo fmt --check`
- macOS 上执行 `cargo build --manifest-path src-tauri/Cargo.toml --release`
- 上传构建出的桌面二进制作为 workflow artifact

## Release

推送 `v*` 格式的 tag 会触发发布工作流。例如：

```bash
git tag v0.1.0
git push origin v0.1.0
```

工作流会在 macOS 上构建 release 二进制，打成 `video-downloader-desktop-macos.zip`，并自动附到 GitHub Release。

## 功能

- 输入 Bilibili 视频链接、`BV` / `av` 号
- 输入 YouTube 视频链接、`youtu.be` 短链接或 11 位视频 ID
- 解析标题、封面、作者、清晰度档位
- 列出多个视频编码流和音频流
- 提供本地代理下载
- 对分离的音视频流支持服务端合并为 `mp4`
- 展示每条视频流、音频流的真实文件大小
- 通过 Chrome 扩展把 Bilibili / YouTube Cookie 推到桌面版本地服务

## Cookie 同步

1. 打开 `chrome://extensions`
2. 打开“开发者模式”
3. 选择“加载已解压的扩展程序”
4. 选择项目里的 `extension/` 目录
5. 保持 Chrome 已登录 Bilibili / YouTube
6. 打开桌面版，输入目标站点链接
7. 点击“从 Chrome 扩展读取 Cookie”

如果没有立刻读到：

- 先在 Chrome 打开一次对应站点页面
- 或手动点一下扩展按钮，触发立即同步

## 说明

- 桌面版本地服务已经迁到 Rust，不再依赖本机 `node`
- 当前仍然依赖本机可执行 `ffmpeg`
- Bilibili 当前实现针对网页端公开可播放视频
- YouTube 当前只支持页面里已直接给出媒体 URL 的流
- 某些 YouTube 视频流如果依赖额外签名解密，当前版本不会列出来
