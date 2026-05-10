const form = document.querySelector("#resolve-form");
const input = document.querySelector("#source-input");
const cookieInput = document.querySelector("#cookie-input");
const button = document.querySelector("#resolve-button");
const syncCookieButton = document.querySelector("#sync-cookie-button");
const result = document.querySelector("#result");
const statusText = document.querySelector("#status-text");
const cover = document.querySelector("#cover");
const owner = document.querySelector("#owner");
const title = document.querySelector("#title");
const stats = document.querySelector("#stats");
const summary = document.querySelector("#summary");
const qualityTags = document.querySelector("#quality-tags");
const notes = document.querySelector("#notes");
const videoStreams = document.querySelector("#video-streams");
const audioStreams = document.querySelector("#audio-streams");
const mergeCommand = document.querySelector("#merge-command");
const videoCount = document.querySelector("#video-count");
const audioCount = document.querySelector("#audio-count");
const bestQuality = document.querySelector("#best-quality");
const defaultAudioNote = document.querySelector("#default-audio-note");
const template = document.querySelector("#stream-card-template");

const defaultDemo = "https://www.bilibili.com/video/BV1acP5z9EL4/";
input.value = defaultDemo;

restoreCookieForCurrentPlatform();
syncCookieButton.title = "桌面版通过本机 Chrome 扩展推送 Cookie 到本地服务。";

input.addEventListener("input", () => {
  restoreCookieForCurrentPlatform();
});

syncCookieButton.addEventListener("click", async () => {
  const platform = detectPlatform(input.value.trim());
  if (!platform) {
    setStatus("先输入 Bilibili 或 YouTube 链接，再读取对应站点 Cookie。", true);
    return;
  }

  setSyncLoading(true);
  setStatus(`正在读取本机 Chrome 扩展同步过来的 ${platformLabel(platform)} Cookie…`);

  try {
    const response = await fetch(`/api/synced-cookie?platform=${encodeURIComponent(platform)}`, {
      cache: "no-store"
    });
    const payload = await response.json();
    if (!response.ok) {
      throw new Error(payload.error || "读取同步 Cookie 失败");
    }
    if (!payload.cookie) {
      throw new Error(
        `还没有收到 ${platformLabel(
          platform
        )} Cookie。请确认 Chrome 已加载 extension/ 目录，然后点一次扩展按钮，或先打开对应站点页面等待扩展自动同步。`
      );
    }

    cookieInput.value = payload.cookie;
    localStorage.setItem(cookieStorageKey(platform), payload.cookie);
    setStatus(
      `已读取 ${platformLabel(platform)} Cookie。来源：${payload.browser || "chrome"} 扩展，更新时间 ${
        payload.updatedAt || "未知"
      }。`
    );
  } catch (error) {
    setStatus(error.message || "桌面端读取 Cookie 失败。", true);
  } finally {
    setSyncLoading(false);
  }
});

form.addEventListener("submit", async (event) => {
  event.preventDefault();
  const source = input.value.trim();
  const cookie = cookieInput.value.trim();
  const platform = detectPlatform(source);

  if (!source || !platform) {
    setStatus("请输入 Bilibili / YouTube 视频链接，或 BV / AV / YouTube 视频 ID。", true);
    return;
  }

  localStorage.setItem(cookieStorageKey(platform), cookie);

  setLoading(true);
  setStatus(`正在解析 ${platformLabel(platform)} 页面和播放信息…`);

  try {
    const response = await fetch("/api/resolve", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ url: source, cookie })
    });

    const payload = await response.json();
    if (!response.ok) {
      throw new Error(payload.error || "解析失败");
    }

    renderResult(payload);
    setStatus(`解析完成。可以直接下载 ${platformLabel(payload.platform)} 音视频流。`);
  } catch (error) {
    result.classList.add("hidden");
    setStatus(error.message || "解析失败", true);
  } finally {
    setLoading(false);
  }
});

function renderResult(payload) {
  const { platform, metadata, qualities, videoStreams: rawVideoList, audioStreams: rawAudioList } = payload;
  const videoList = [...rawVideoList].sort(sortStreams);
  const audioList = [...rawAudioList].sort(sortStreams);
  cover.src = metadata.cover || "";
  cover.alt = metadata.title || "";
  owner.textContent = metadata.owner ? `${metadata.ownerLabel || "作者"} · ${metadata.owner}` : "作者未知";
  title.textContent = metadata.title || "未命名视频";
  stats.textContent = formatStats(metadata.stats, metadata.duration);
  summary.textContent = metadata.description || "没有拿到简介。";

  qualityTags.replaceChildren(
    ...[
      createTag(platformLabel(platform)),
      ...qualities.accepted.map((item) => createTag(item.label))
    ]
  );

  notes.replaceChildren(
    ...(payload.notes || []).map((line) => {
      const item = document.createElement("p");
      item.textContent = line;
      return item;
    })
  );

  videoStreams.replaceChildren(...videoList.map((stream) => renderStreamCard(stream)));
  audioStreams.replaceChildren(...audioList.map((stream) => renderStreamCard(stream)));
  videoCount.textContent = String(videoList.length);
  audioCount.textContent = String(audioList.length);
  bestQuality.textContent = videoList[0]?.sizeLabel || qualities.accepted[0]?.label || "未解析";
  defaultAudioNote.textContent = audioList[0]
    ? `默认音轨：${audioList[0].sizeLabel} · ${audioList[0].codec || "unknown"}`
    : "默认音轨：当前视频没有返回独立音频流。";

  const firstVideo = videoList.find((stream) => !stream.hasAudio);
  const firstAudio = audioList[0];
  mergeCommand.textContent =
    firstVideo && firstAudio
      ? `ffmpeg -i "${firstVideo.filename}" -i "${firstAudio.filename}" -c copy "${safeTitle(
          metadata.title
        )}.mp4"`
      : "当前没有需要手动合并的独立视频流。";

  result.classList.remove("hidden");
}

function renderStreamCard(stream) {
  const node = template.content.firstElementChild.cloneNode(true);
  node.querySelector(".stream-name").textContent =
    stream.kind === "video" ? `${stream.sizeLabel}` : `音频 ${stream.id}`;
  node.querySelector(".stream-badge").textContent =
    stream.kind === "video" ? `Q${stream.id}` : "Audio";
  node.querySelector(".stream-codec").textContent = `Codec · ${stream.codec || "unknown"}`;
  node.querySelector(".stream-meta").textContent =
    stream.kind === "video" ? formatVideoMeta(stream) : formatAudioMeta(stream);

  const downloadLink = node.querySelector(".download-link");
  const mergeLink = node.querySelector(".merge-link");
  downloadLink.href = stream.downloadUrl;
  downloadLink.download = stream.filename;
  downloadLink.textContent = `下载 ${stream.kind === "video" ? (stream.hasAudio ? "MP4" : "视频流") : "音频"}`;

  bindDownloadLink(downloadLink, node, {
    url: stream.downloadUrl,
    filename: stream.filename,
    label: downloadLink.textContent
  });

  if (stream.kind === "video" && stream.mergedDownloadUrl && !stream.hasAudio) {
    const mergedFilename = safeTitle(title.textContent || "video") + ".mp4";
    mergeLink.href = stream.mergedDownloadUrl;
    mergeLink.download = mergedFilename;
    mergeLink.textContent = "下载 MP4";
    bindDownloadLink(mergeLink, node, {
      url: stream.mergedDownloadUrl,
      filename: mergedFilename,
      label: "下载 MP4"
    });
  } else {
    mergeLink.remove();
  }

  node.querySelector(".copy-link").addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(
        stream.kind === "video" && stream.mergedDownloadUrl && !stream.hasAudio
          ? stream.mergedDownloadUrl
          : stream.remote
      );
      setStatus(`已复制 ${stream.kind} 下载地址。`);
    } catch {
      setStatus("复制失败。浏览器可能禁用了剪贴板权限。", true);
    }
  });

  return node;
}

function bindDownloadLink(link, card, download) {
  link.addEventListener("click", async (event) => {
    event.preventDefault();
    if (link.classList.contains("is-disabled")) {
      return;
    }
    await downloadWithProgress(card, link, download);
  });
}

async function downloadWithProgress(card, activeLink, { url, filename, label }) {
  const links = [...card.querySelectorAll(".download-link, .merge-link")];
  const progress = card.querySelector(".download-progress");
  const bar = card.querySelector(".download-progress-bar");
  const text = card.querySelector(".download-progress-text");

  setDownloadControls(links, true);
  progress.hidden = false;
  progress.classList.remove("is-error", "is-indeterminate");
  bar.style.width = "0%";
  text.textContent = `${label}：正在连接…`;
  setStatus(`${label} 已开始，正在连接下载服务…`);

  try {
    const response = await window.fetch(url, { cache: "no-store" });
    if (!response.ok) {
      const payload = await response.json().catch(() => null);
      throw new Error(payload?.error || `下载失败：HTTP ${response.status}`);
    }

    const total = Number(response.headers.get("content-length") || 0);
    const chunks = [];
    let received = 0;

    if (!response.body) {
      progress.classList.add("is-indeterminate");
      text.textContent = `${label}：正在接收文件…`;
      chunks.push(await response.blob());
    } else {
      const reader = response.body.getReader();
      if (!total) {
        progress.classList.add("is-indeterminate");
      }

      while (true) {
        const { done, value } = await reader.read();
        if (done) {
          break;
        }
        chunks.push(value);
        received += value.byteLength;

        if (total) {
          const percent = Math.min(100, Math.round((received / total) * 100));
          bar.style.width = `${percent}%`;
          text.textContent = `${label}：${percent}% · ${formatBytes(received)} / ${formatBytes(total)}`;
        } else {
          text.textContent = `${label}：已接收 ${formatBytes(received)}`;
        }
      }
    }

    progress.classList.remove("is-indeterminate");
    bar.style.width = "100%";
    text.textContent = `${label}：正在保存…`;

    const blob = chunks.length === 1 && chunks[0] instanceof Blob ? chunks[0] : new Blob(chunks);
    saveBlob(blob, filename);

    text.textContent = `${label}：完成 · ${formatBytes(blob.size)}`;
    setStatus(`${label} 完成：${filename}`);
  } catch (error) {
    progress.classList.remove("is-indeterminate");
    progress.classList.add("is-error");
    text.textContent = error.message || "下载失败。";
    setStatus(error.message || "下载失败。", true);
  } finally {
    setDownloadControls(links, false);
    activeLink.blur();
  }
}

function setDownloadControls(links, disabled) {
  links.forEach((link) => {
    link.classList.toggle("is-disabled", disabled);
    link.setAttribute("aria-disabled", String(disabled));
  });
}

function saveBlob(blob, filename) {
  const objectUrl = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = objectUrl;
  link.download = filename || "download.bin";
  document.body.appendChild(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(objectUrl), 30_000);
}

function sortStreams(left, right) {
  const leftPixels = Number(left.height || 0) * Number(left.width || 0);
  const rightPixels = Number(right.height || 0) * Number(right.width || 0);
  if (leftPixels !== rightPixels) {
    return rightPixels - leftPixels;
  }
  return Number(right.bandwidth || right.id || 0) - Number(left.bandwidth || left.id || 0);
}

function formatVideoMeta(stream) {
  const bits = [stream.mimeType];

  if (stream.bandwidth) {
    bits.push(`${Math.round(stream.bandwidth / 1000)} kbps`);
  }

  if (stream.sizeLabelExact) {
    bits.push(`原始 ${stream.sizeLabelExact}`);
  }

  if (stream.mergedSizeLabel && !stream.hasAudio) {
    bits.push(`MP4 约 ${stream.mergedSizeLabel}`);
  }

  if (stream.hasAudio) {
    bits.push("已含音频");
  }

  return bits.join(" · ");
}

function formatAudioMeta(stream) {
  const bits = [stream.mimeType, stream.sizeLabel];

  if (stream.sizeLabelExact) {
    bits.push(`文件 ${stream.sizeLabelExact}`);
  }

  return bits.join(" · ");
}

function setLoading(loading) {
  button.disabled = loading;
  button.textContent = loading ? "解析中…" : "解析视频";
}

function setSyncLoading(loading) {
  syncCookieButton.disabled = loading;
  syncCookieButton.textContent = loading ? "同步中…" : "从 Chrome 扩展读取 Cookie";
}

function setStatus(message, isError = false) {
  statusText.textContent = message;
  statusText.parentElement.style.borderColor = isError
    ? "rgba(255, 122, 151, 0.28)"
    : "rgba(134, 185, 255, 0.18)";
  statusText.previousElementSibling.style.background = isError ? "var(--danger)" : "var(--accent-2)";
  statusText.previousElementSibling.style.boxShadow = isError
    ? "0 0 0 8px rgba(255, 122, 151, 0.12)"
    : "0 0 0 8px rgba(114, 240, 178, 0.12)";
}

function formatStats(rawStats = {}, duration = 0) {
  const bits = [];

  if (rawStats.view != null) {
    bits.push(`播放 ${formatNumber(rawStats.view)}`);
  }
  if (rawStats.like != null) {
    bits.push(`点赞 ${formatNumber(rawStats.like)}`);
  }
  if (rawStats.favorite != null) {
    bits.push(`收藏 ${formatNumber(rawStats.favorite)}`);
  }
  if (duration) {
    bits.push(`时长 ${formatDuration(duration)}`);
  }

  return bits.join(" · ") || "没有更多统计信息。";
}

function formatNumber(value) {
  if (!value) {
    return "0";
  }
  return new Intl.NumberFormat("zh-CN").format(value);
}

function formatDuration(totalSeconds) {
  const seconds = Number(totalSeconds || 0);
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = seconds % 60;

  if (h > 0) {
    return `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  }
  return `${m}:${String(s).padStart(2, "0")}`;
}

function formatBytes(bytes) {
  const value = Number(bytes || 0);
  if (!value) {
    return "0 B";
  }

  const units = ["B", "KB", "MB", "GB"];
  const exponent = Math.min(Math.floor(Math.log(value) / Math.log(1024)), units.length - 1);
  const amount = value / 1024 ** exponent;
  return `${amount >= 10 || exponent === 0 ? amount.toFixed(0) : amount.toFixed(1)} ${units[exponent]}`;
}

function safeTitle(value = "output") {
  return String(value).replace(/[<>:"/\\|?*\u0000-\u001f]/g, "-").trim();
}

function createTag(text) {
  const tag = document.createElement("span");
  tag.textContent = text;
  return tag;
}

function detectPlatform(source) {
  if (!source) {
    return null;
  }

  if (/^BV[\w]+$/i.test(source) || /^av\d+$/i.test(source) || /(^https?:\/\/)?([^/]+\.)?bilibili\.com/i.test(source)) {
    return "bilibili";
  }

  if (/^[a-zA-Z0-9_-]{11}$/.test(source) || /(^https?:\/\/)?(www\.)?(youtube\.com|youtu\.be)\//i.test(source)) {
    return "youtube";
  }

  return null;
}

function platformLabel(platform) {
  return platform === "youtube" ? "YouTube" : "Bilibili";
}

function cookieStorageKey(platform) {
  return `${platform}-cookie`;
}

function restoreCookieForCurrentPlatform() {
  const platform = detectPlatform(input.value.trim());
  cookieInput.value = platform ? localStorage.getItem(cookieStorageKey(platform)) || "" : "";
}
