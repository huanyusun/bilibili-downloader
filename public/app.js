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
cookieInput.value = localStorage.getItem("bilibili-cookie") || "";
let extensionAvailable = false;

window.addEventListener("message", (event) => {
  if (event.source !== window || !event.data || event.data.source !== "bilibili-downloader-extension") {
    return;
  }

  if (event.data.type === "extension-ready") {
    extensionAvailable = true;
    syncCookieButton.textContent = "从扩展同步 Cookie";
    return;
  }

  if (event.data.type === "cookie-sync-result") {
    setSyncLoading(false);
    if (!event.data.ok) {
      setStatus(event.data.error || "扩展同步 Cookie 失败。", true);
      return;
    }

    cookieInput.value = event.data.cookie || "";
    localStorage.setItem("bilibili-cookie", cookieInput.value);
    setStatus("已从扩展同步 Bilibili Cookie。");
  }
});

window.postMessage(
  {
    source: "bilibili-downloader-page",
    type: "ping-extension"
  },
  window.location.origin
);

syncCookieButton.addEventListener("click", async () => {
  if (!extensionAvailable) {
    setStatus("还没检测到扩展。先在 Chrome 的扩展管理页加载 `extension/` 目录。", true);
    return;
  }

  setSyncLoading(true);
  setStatus("正在通过扩展读取 Bilibili Cookie…");
  window.postMessage(
    {
      source: "bilibili-downloader-page",
      type: "sync-cookie"
    },
    window.location.origin
  );
});

form.addEventListener("submit", async (event) => {
  event.preventDefault();
  const source = input.value.trim();
  const cookie = cookieInput.value.trim();
  if (!source) {
    setStatus("请输入视频链接或 BV 号。", true);
    return;
  }

  localStorage.setItem("bilibili-cookie", cookie);

  setLoading(true);
  setStatus("正在解析页面和 DASH 播放信息…");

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
    setStatus("解析完成。可以直接下载视频流和音频流。");
  } catch (error) {
    result.classList.add("hidden");
    setStatus(error.message || "解析失败", true);
  } finally {
    setLoading(false);
  }
});

function renderResult(payload) {
  const { metadata, qualities, videoStreams: rawVideoList, audioStreams: rawAudioList } = payload;
  const videoList = [...rawVideoList].sort(sortStreams);
  const audioList = [...rawAudioList].sort(sortStreams);
  cover.src = metadata.cover || "";
  cover.alt = metadata.title || "";
  owner.textContent = metadata.owner ? `UP 主 · ${metadata.owner}` : "UP 主未知";
  title.textContent = metadata.title || "未命名视频";
  stats.textContent = formatStats(metadata.stats, metadata.duration);
  summary.textContent = metadata.description || "没有拿到简介。";

  qualityTags.replaceChildren(
    ...qualities.accepted.map((item) => {
      const tag = document.createElement("span");
      tag.textContent = item.label;
      return tag;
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

  const firstVideo = videoList[0];
  const firstAudio = audioList[0];
  mergeCommand.textContent =
    firstVideo && firstAudio
      ? `ffmpeg -i "${firstVideo.filename}" -i "${firstAudio.filename}" -c copy "${safeTitle(
          metadata.title
        )}.mp4"`
      : "没有足够的流信息来生成 ffmpeg 命令。";

  result.classList.remove("hidden");
}

function renderStreamCard(stream) {
  const node = template.content.firstElementChild.cloneNode(true);
  node.querySelector(".stream-name").textContent =
    stream.kind === "video" ? `${stream.sizeLabel}` : `音频 ${stream.id}`;
  node.querySelector(".stream-badge").textContent = stream.kind === "video" ? `Q${stream.id}` : "Audio";
  node.querySelector(".stream-codec").textContent = `Codec · ${stream.codec || "unknown"}`;
  node.querySelector(".stream-meta").textContent =
    stream.kind === "video"
      ? formatVideoMeta(stream)
      : formatAudioMeta(stream);

  const downloadLink = node.querySelector(".download-link");
  const mergeLink = node.querySelector(".merge-link");
  downloadLink.href = stream.downloadUrl;
  downloadLink.download = stream.filename;
  downloadLink.textContent = `下载 ${stream.kind === "video" ? "视频" : "音频"}`;

  if (stream.kind === "video" && stream.mergedDownloadUrl) {
    mergeLink.href = stream.mergedDownloadUrl;
    mergeLink.download = safeTitle(title.textContent || "bilibili-video") + ".mp4";
    mergeLink.textContent = "下载 MP4";
  } else {
    mergeLink.remove();
  }

  node.querySelector(".copy-link").addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(
        stream.kind === "video" && stream.mergedDownloadUrl ? stream.mergedDownloadUrl : stream.remote
      );
      setStatus(`已复制 ${stream.kind} 下载地址。`);
    } catch {
      setStatus("复制失败。浏览器可能禁用了剪贴板权限。", true);
    }
  });

  return node;
}

function sortStreams(left, right) {
  return Number(right.bandwidth || right.id || 0) - Number(left.bandwidth || left.id || 0);
}

function formatVideoMeta(stream) {
  const bits = [
    stream.mimeType,
    `${Math.round((stream.bandwidth || 0) / 1000)} kbps`
  ];

  if (stream.sizeLabelExact) {
    bits.push(`原始 ${stream.sizeLabelExact}`);
  }

  if (stream.mergedSizeLabel) {
    bits.push(`MP4 约 ${stream.mergedSizeLabel}`);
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
  syncCookieButton.textContent = loading ? "同步中…" : "从扩展同步 Cookie";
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
  const bits = [
    `播放 ${formatNumber(rawStats.view)}`,
    `点赞 ${formatNumber(rawStats.like)}`,
    `收藏 ${formatNumber(rawStats.favorite)}`,
    `时长 ${formatDuration(duration)}`
  ];
  return bits.join(" · ");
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

function safeTitle(value = "output") {
  return String(value).replace(/[<>:"/\\|?*\u0000-\u001f]/g, "-").trim();
}
