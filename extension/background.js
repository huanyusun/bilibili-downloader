const COOKIE_TARGETS = {
  bilibili: {
    url: "https://www.bilibili.com/",
    label: "Bilibili",
    domainHints: ["bilibili.com"]
  },
  youtube: {
    url: "https://www.youtube.com/",
    label: "YouTube",
    domainHints: ["youtube.com", "youtu.be"]
  }
};

const LOCAL_BRIDGE_URL = "http://127.0.0.1:4321/api/extension-cookie";

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  if (message?.type !== "get-site-cookie") {
    return false;
  }

  const platform = String(message.platform || "").trim().toLowerCase();
  getSiteCookie(platform)
    .then((cookie) => sendResponse({ ok: true, cookie, platform }))
    .catch((error) => {
      sendResponse({
        ok: false,
        platform,
        error: error instanceof Error ? error.message : "Unknown error"
      });
    });

  return true;
});

chrome.runtime.onInstalled.addListener(() => {
  void syncAllCookies();
});

chrome.runtime.onStartup.addListener(() => {
  void syncAllCookies();
});

chrome.action.onClicked.addListener(() => {
  void syncAllCookies();
});

chrome.cookies.onChanged.addListener((changeInfo) => {
  const platform = detectPlatformByDomain(changeInfo.cookie?.domain || "");
  if (!platform) {
    return;
  }

  void syncPlatformCookie(platform);
});

async function syncAllCookies() {
  await Promise.allSettled(Object.keys(COOKIE_TARGETS).map((platform) => syncPlatformCookie(platform)));
}

async function syncPlatformCookie(platform) {
  try {
    const cookie = await getSiteCookie(platform);
    await fetch(LOCAL_BRIDGE_URL, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        platform,
        cookie,
        browser: "chrome"
      })
    });
  } catch (error) {
    console.debug("cookie sync skipped", platform, error);
  }
}

async function getSiteCookie(platform) {
  const target = COOKIE_TARGETS[platform];
  if (!target) {
    throw new Error("不支持的 Cookie 站点。");
  }

  const cookies = await chrome.cookies.getAll({ url: target.url });
  if (!cookies.length) {
    throw new Error(`没有读到 ${target.label} Cookie。请先在当前浏览器登录 ${target.label}。`);
  }

  return cookies
    .filter((item) => !item.expirationDate || item.expirationDate * 1000 > Date.now())
    .sort((left, right) => left.name.localeCompare(right.name))
    .map((item) => `${item.name}=${item.value}`)
    .join("; ");
}

function detectPlatformByDomain(domain) {
  const raw = String(domain || "").toLowerCase();
  for (const [platform, target] of Object.entries(COOKIE_TARGETS)) {
    if (target.domainHints.some((hint) => raw.includes(hint))) {
      return platform;
    }
  }
  return null;
}
