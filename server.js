import { createServer } from "node:http";
import { createReadStream, createWriteStream } from "node:fs";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { pipeline } from "node:stream/promises";
import { Readable } from "node:stream";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const publicDir = path.join(__dirname, "public");
const port = Number(process.env.PORT || 4321);
const host = process.env.HOST || "127.0.0.1";

const USER_AGENT =
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/146.0.0.0 Safari/537.36";

const JSON_HEADERS = {
  "content-type": "application/json; charset=utf-8",
  "cache-control": "no-store"
};

const ALLOWED_MEDIA_HOST_SUFFIXES = [
  ".bilivideo.com",
  ".hdslb.com"
];

createServer(async (req, res) => {
  try {
    const requestUrl = new URL(req.url || "/", `http://${req.headers.host || "localhost"}`);

    if (req.method === "GET" && requestUrl.pathname === "/") {
      return sendFile(res, "index.html", "text/html; charset=utf-8");
    }

    if (req.method === "GET" && requestUrl.pathname === "/app.css") {
      return sendFile(res, "app.css", "text/css; charset=utf-8");
    }

    if (req.method === "GET" && requestUrl.pathname === "/app.js") {
      return sendFile(res, "app.js", "application/javascript; charset=utf-8");
    }

    if (req.method === "POST" && requestUrl.pathname === "/api/resolve") {
      const body = await readJsonBody(req);
      const source = normalizeSource(body?.url);
      const pageUrl = toVideoPageUrl(source);
      const details = await resolveBilibiliVideo(pageUrl, body?.cookie);
      return json(res, 200, details);
    }

    if ((req.method === "GET" || req.method === "HEAD") && requestUrl.pathname === "/api/download") {
      const remote = requestUrl.searchParams.get("remote");
      const filename = requestUrl.searchParams.get("filename") || "bilibili.bin";
      return proxyDownload(remote, filename, res, req.method === "HEAD");
    }

    if ((req.method === "GET" || req.method === "HEAD") && requestUrl.pathname === "/api/download-merged") {
      const videoRemote = requestUrl.searchParams.get("video");
      const audioRemote = requestUrl.searchParams.get("audio");
      const filename = requestUrl.searchParams.get("filename") || "bilibili-video.mp4";
      return mergedDownload(videoRemote, audioRemote, filename, res, req.method === "HEAD");
    }

    if (req.method === "GET" && requestUrl.pathname === "/api/health") {
      return json(res, 200, { ok: true });
    }

    res.writeHead(404, { "content-type": "text/plain; charset=utf-8" });
    res.end("Not found");
  } catch (error) {
    const status = error?.statusCode || 500;
    json(res, status, {
      error: error instanceof Error ? error.message : "Unknown error"
    });
  }
}).listen(port, host, () => {
  console.log(`Bilibili downloader listening on http://${host}:${port}`);
});

async function sendFile(res, fileName, contentType) {
  const content = await readFile(path.join(publicDir, fileName));
  res.writeHead(200, { "content-type": contentType });
  res.end(content);
}

function json(res, statusCode, payload) {
  res.writeHead(statusCode, JSON_HEADERS);
  res.end(JSON.stringify(payload, null, 2));
}

async function readJsonBody(req) {
  const chunks = [];
  for await (const chunk of req) {
    chunks.push(chunk);
  }

  if (chunks.length === 0) {
    return {};
  }

  return JSON.parse(Buffer.concat(chunks).toString("utf8"));
}

function normalizeSource(value) {
  const raw = String(value || "").trim();
  if (!raw) {
    throw httpError(400, "请输入 Bilibili 视频链接、BV 号或 AV 号。");
  }
  return raw;
}

function toVideoPageUrl(source) {
  if (/^https?:\/\//i.test(source)) {
    const url = new URL(source);
    if (!/(\.|^)bilibili\.com$/i.test(url.hostname)) {
      throw httpError(400, "当前只支持 bilibili.com 视频页。");
    }
    return url.toString();
  }

  if (/^BV[\w]+$/i.test(source)) {
    return `https://www.bilibili.com/video/${source}/`;
  }

  if (/^av\d+$/i.test(source)) {
    return `https://www.bilibili.com/video/${source}/`;
  }

  throw httpError(400, "无法识别输入。请提供完整视频链接、BV 号或 AV 号。");
}

async function resolveBilibiliVideo(pageUrl, cookie) {
  const response = await fetch(pageUrl, {
    headers: {
      "user-agent": USER_AGENT,
      referer: "https://www.bilibili.com/",
      accept:
        "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8",
      "accept-language": "zh-CN,zh;q=0.9,en;q=0.8",
      ...(cookie ? { cookie: String(cookie) } : {})
    }
  });

  if (!response.ok) {
    throw httpError(response.status, `抓取页面失败: HTTP ${response.status}`);
  }

  const html = await response.text();
  const initialState = parseAssignedObject(html, "window.__INITIAL_STATE__");
  const playinfo = parseAssignedObject(html, "window.__playinfo__");

  if (!initialState?.videoData || !playinfo?.data?.dash) {
    throw httpError(502, "页面里没有找到可用的播放信息，可能需要登录或该视频不支持网页 DASH。");
  }

  const videoData = initialState.videoData;
  const dash = playinfo.data.dash;
  const safeTitle = sanitizeFileName(videoData.title || initialState.bvid || "bilibili-video");
  const bvid = videoData.bvid || initialState.bvid;
  const cid = videoData.cid || initialState.cid;
  const defaultAudio = dash.audio?.[0] || null;
  const videoStreams = (dash.video || []).map((stream, index) =>
    mapStream({
      kind: "video",
      stream,
      index,
      safeTitle,
      bvid,
      cid,
      defaultAudio
    })
  );
  const audioStreams = (dash.audio || []).map((stream, index) =>
    mapStream({
      kind: "audio",
      stream,
      index,
      safeTitle,
      bvid,
      cid
    })
  );
  const sizedVideoStreams = await attachStreamSizes(videoStreams, defaultAudio);
  const sizedAudioStreams = await attachStreamSizes(audioStreams);

  return {
    source: {
      pageUrl,
      bvid,
      aid: videoData.aid || initialState.aid,
      cid
    },
    metadata: {
      title: videoData.title,
      owner: videoData.owner?.name,
      duration: videoData.duration,
      cover: absolutizeCover(videoData.pic),
      description: flattenDescription(videoData.desc_v2),
      stats: videoData.stat || {},
      pages: (videoData.pages || []).map((page) => ({
        cid: page.cid,
        page: page.page,
        part: page.part,
        duration: page.duration
      }))
    },
    qualities: {
      current: playinfo.data.quality,
      accepted: zipQualities(
        playinfo.data.accept_quality || [],
        playinfo.data.accept_description || []
      )
    },
    videoStreams: sizedVideoStreams,
    audioStreams: sizedAudioStreams,
    subtitles: ((videoData.subtitle && videoData.subtitle.list) || []).map((item) => ({
      id: item.id_str || String(item.id),
      language: item.lan,
      languageLabel: item.lan_doc,
      subtitleUrl: item.subtitle_url || null
    })),
    raw: {
      format: playinfo.data.format,
      type: playinfo.data.type,
      timelength: playinfo.data.timelength
    }
  };
}

async function attachStreamSizes(streams, defaultAudio = null) {
  return Promise.all(
    streams.map(async (stream) => {
      const sizeBytes = await fetchContentLength(stream.remote);
      const mergedSizeBytes =
        stream.kind === "video" && defaultAudio?.baseUrl
          ? sumSizes(sizeBytes, await fetchContentLength(defaultAudio.baseUrl))
          : null;

      return {
        ...stream,
        sizeBytes,
        mergedSizeBytes,
        sizeLabelExact: formatBytes(sizeBytes),
        mergedSizeLabel: formatBytes(mergedSizeBytes)
      };
    })
  );
}

function zipQualities(ids, descriptions) {
  return ids.map((id, index) => ({
    id,
    label: descriptions[index] || String(id)
  }));
}

function mapStream({ kind, stream, index, safeTitle, bvid, cid, defaultAudio }) {
  const remote = stream.baseUrl || stream.base_url || stream.backupUrl?.[0] || stream.backup_url?.[0];
  const extension = kind === "audio" ? "m4s" : "m4s";
  const qualityPart =
    kind === "video"
      ? `${stream.width || 0}x${stream.height || 0}-${stream.id}`
      : `audio-${stream.id}`;
  const filename = sanitizeFileName(`${safeTitle}-${qualityPart}.${extension}`);

  return {
    id: stream.id,
    kind,
    codec: stream.codecs,
    mimeType: stream.mimeType,
    bandwidth: stream.bandwidth,
    width: stream.width || null,
    height: stream.height || null,
    frameRate: stream.frameRate || null,
    sizeLabel:
      kind === "video"
        ? `${stream.width || 0} x ${stream.height || 0}`
        : `${Math.round((stream.bandwidth || 0) / 1000)} kbps`,
    remote,
    filename,
    downloadUrl: `/api/download?remote=${encodeURIComponent(remote)}&filename=${encodeURIComponent(
      filename
    )}`,
    mergedDownloadUrl:
      kind === "video" && defaultAudio?.baseUrl
        ? `/api/download-merged?video=${encodeURIComponent(remote)}&audio=${encodeURIComponent(
            defaultAudio.baseUrl
          )}&filename=${encodeURIComponent(`${safeTitle}.mp4`)}`
        : null,
    mergeHint:
      kind === "video"
        ? `ffmpeg -i "${filename}" -i "${safeTitle}-audio-30232.m4s" -c copy "${safeTitle}.mp4"`
        : null,
    source: {
      bvid,
      cid,
      index
    }
  };
}

function flattenDescription(descV2) {
  if (!Array.isArray(descV2)) {
    return "";
  }
  return descV2.map((item) => item.raw_text).join("\n").trim();
}

function absolutizeCover(pic) {
  if (!pic) {
    return null;
  }
  if (pic.startsWith("//")) {
    return `https:${pic}`;
  }
  if (pic.startsWith("http://")) {
    return pic.replace("http://", "https://");
  }
  return pic;
}

function parseAssignedObject(html, variableName) {
  const marker = `${variableName}=`;
  const start = html.indexOf(marker);
  if (start === -1) {
    throw httpError(502, `页面里没有找到 ${variableName}`);
  }

  const jsonStart = html.indexOf("{", start);
  if (jsonStart === -1) {
    throw httpError(502, `${variableName} 后面没有对象字面量`);
  }

  const jsonText = sliceBalancedObject(html, jsonStart);
  return JSON.parse(jsonText);
}

function sliceBalancedObject(input, startIndex) {
  let depth = 0;
  let inString = false;
  let quote = "";
  let escaped = false;

  for (let index = startIndex; index < input.length; index += 1) {
    const char = input[index];

    if (inString) {
      if (escaped) {
        escaped = false;
        continue;
      }
      if (char === "\\") {
        escaped = true;
        continue;
      }
      if (char === quote) {
        inString = false;
      }
      continue;
    }

    if (char === "\"" || char === "'") {
      inString = true;
      quote = char;
      continue;
    }

    if (char === "{") {
      depth += 1;
    } else if (char === "}") {
      depth -= 1;
      if (depth === 0) {
        return input.slice(startIndex, index + 1);
      }
    }
  }

  throw httpError(502, "对象字面量解析失败");
}

async function proxyDownload(remote, filename, res, headersOnly = false) {
  if (!remote) {
    throw httpError(400, "缺少 remote 参数");
  }

  const mediaUrl = new URL(remote);
  if (!isAllowedMediaHost(mediaUrl.hostname)) {
    throw httpError(400, "只允许代理 Bilibili 媒体资源");
  }

  const upstream = await fetch(mediaUrl, {
    method: headersOnly ? "HEAD" : "GET",
    headers: {
      "user-agent": USER_AGENT,
      referer: "https://www.bilibili.com/",
      origin: "https://www.bilibili.com"
    }
  });

  if (!upstream.ok && upstream.status !== 206) {
    throw httpError(upstream.status, `下载失败: HTTP ${upstream.status}`);
  }

  const contentType = upstream.headers.get("content-type") || "application/octet-stream";
  const contentLength = upstream.headers.get("content-length");
  const fallbackName = asciiFallbackFileName(filename);

  res.writeHead(200, {
    "content-type": contentType,
    "content-disposition":
      `attachment; filename="${fallbackName}"; filename*=UTF-8''${encodeURIComponent(filename)}`,
    "cache-control": "no-store",
    "accept-ranges": "none",
    "x-content-type-options": "nosniff",
    ...(contentLength ? { "content-length": contentLength } : {}),
  });

  if (headersOnly) {
    res.end();
    return;
  }

  for await (const chunk of upstream.body) {
    res.write(chunk);
  }
  res.end();
}

async function fetchContentLength(remote) {
  if (!remote) {
    return null;
  }

  const mediaUrl = new URL(remote);
  if (!isAllowedMediaHost(mediaUrl.hostname)) {
    return null;
  }

  try {
    const upstream = await fetch(mediaUrl, {
      method: "HEAD",
      headers: {
        "user-agent": USER_AGENT,
        referer: "https://www.bilibili.com/",
        origin: "https://www.bilibili.com"
      }
    });

    if (!upstream.ok && upstream.status !== 206) {
      return null;
    }

    const contentLength = upstream.headers.get("content-length");
    return contentLength ? Number(contentLength) || null : null;
  } catch {
    return null;
  }
}

async function mergedDownload(videoRemote, audioRemote, filename, res, headersOnly = false) {
  if (!videoRemote || !audioRemote) {
    throw httpError(400, "缺少 video 或 audio 参数");
  }

  const safeFileName = sanitizeFileName(filename).replace(/\.mp4$/i, "") + ".mp4";
  const fallbackName = asciiFallbackFileName(safeFileName);

  res.writeHead(200, {
    "content-type": "video/mp4",
    "content-disposition":
      `attachment; filename="${fallbackName}"; filename*=UTF-8''${encodeURIComponent(safeFileName)}`,
    "cache-control": "no-store",
    "x-content-type-options": "nosniff"
  });

  if (headersOnly) {
    res.end();
    return;
  }

  const workDir = await mkdtemp(path.join(tmpdir(), "bilibili-downloader-"));
  const videoPath = path.join(workDir, "video.m4s");
  const audioPath = path.join(workDir, "audio.m4s");
  const outputPath = path.join(workDir, "output.mp4");

  try {
    await Promise.all([
      downloadRemoteFile(videoRemote, videoPath),
      downloadRemoteFile(audioRemote, audioPath)
    ]);

    await runFfmpeg(videoPath, audioPath, outputPath);

    await pipeline(createReadStream(outputPath), res);
  } finally {
    await rm(workDir, { recursive: true, force: true });
  }
}

async function downloadRemoteFile(remote, filePath) {
  const mediaUrl = new URL(remote);
  if (!isAllowedMediaHost(mediaUrl.hostname)) {
    throw httpError(400, "只允许下载 Bilibili 媒体资源");
  }

  const upstream = await fetch(mediaUrl, {
    headers: {
      "user-agent": USER_AGENT,
      referer: "https://www.bilibili.com/",
      origin: "https://www.bilibili.com"
    }
  });

  if (!upstream.ok && upstream.status !== 206) {
    throw httpError(upstream.status, `下载媒体失败: HTTP ${upstream.status}`);
  }

  if (!upstream.body) {
    throw httpError(502, "上游媒体响应没有 body");
  }

  await pipeline(Readable.fromWeb(upstream.body), createWriteStream(filePath));
}

async function runFfmpeg(videoPath, audioPath, outputPath) {
  await new Promise((resolve, reject) => {
    const child = spawn("ffmpeg", [
      "-y",
      "-i",
      videoPath,
      "-i",
      audioPath,
      "-c",
      "copy",
      outputPath
    ]);

    let stderr = "";
    child.stderr.on("data", (chunk) => {
      stderr += chunk.toString("utf8");
    });

    child.on("error", reject);
    child.on("close", (code) => {
      if (code === 0) {
        resolve();
        return;
      }
      reject(httpError(500, `ffmpeg 合并失败: ${stderr.trim() || `exit ${code}`}`));
    });
  });
}

function isAllowedMediaHost(hostname) {
  return ALLOWED_MEDIA_HOST_SUFFIXES.some((suffix) => hostname.endsWith(suffix));
}

function sanitizeFileName(input) {
  return String(input)
    .replace(/[<>:"/\\|?*\u0000-\u001f]/g, "-")
    .replace(/\s+/g, " ")
    .trim()
    .slice(0, 160);
}

function asciiFallbackFileName(input) {
  const cleaned = String(input)
    .replace(/[^\x20-\x7e]/g, "-")
    .replace(/["\\]/g, "-")
    .replace(/\s+/g, " ")
    .trim();

  return cleaned || "bilibili-download.m4s";
}

function sumSizes(left, right) {
  if (typeof left !== "number" || typeof right !== "number") {
    return null;
  }
  return left + right;
}

function formatBytes(value) {
  if (typeof value !== "number" || Number.isNaN(value) || value <= 0) {
    return null;
  }

  const units = ["B", "KB", "MB", "GB"];
  let size = value;
  let index = 0;

  while (size >= 1024 && index < units.length - 1) {
    size /= 1024;
    index += 1;
  }

  const precision = index === 0 ? 0 : index === 1 ? 1 : 2;
  return `${size.toFixed(precision)} ${units[index]}`;
}

function httpError(statusCode, message) {
  const error = new Error(message);
  error.statusCode = statusCode;
  return error;
}
