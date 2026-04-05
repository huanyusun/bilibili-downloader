const TARGET_URL = "https://www.bilibili.com/";

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  if (message?.type !== "get-bilibili-cookie") {
    return false;
  }

  getBilibiliCookie()
    .then((cookie) => sendResponse({ ok: true, cookie }))
    .catch((error) => {
      sendResponse({
        ok: false,
        error: error instanceof Error ? error.message : "Unknown error"
      });
    });

  return true;
});

async function getBilibiliCookie() {
  const cookies = await chrome.cookies.getAll({ url: TARGET_URL });
  if (!cookies.length) {
    throw new Error("没有读到 Bilibili Cookie。请先在当前浏览器登录 Bilibili。");
  }

  return cookies
    .filter((item) => !item.expirationDate || item.expirationDate * 1000 > Date.now())
    .sort((left, right) => left.name.localeCompare(right.name))
    .map((item) => `${item.name}=${item.value}`)
    .join("; ");
}
