window.postMessage(
  {
    source: "bilibili-downloader-extension",
    type: "extension-ready"
  },
  window.location.origin
);

window.addEventListener("message", (event) => {
  if (event.source !== window || !event.data || event.data.source !== "bilibili-downloader-page") {
    return;
  }

  if (event.data.type !== "sync-cookie") {
    return;
  }

  chrome.runtime.sendMessage({ type: "get-bilibili-cookie" }, (response) => {
    const error = chrome.runtime.lastError;
    if (error) {
      window.postMessage(
        {
          source: "bilibili-downloader-extension",
          type: "cookie-sync-result",
          ok: false,
          error: error.message
        },
        window.location.origin
      );
      return;
    }

    window.postMessage(
      {
        source: "bilibili-downloader-extension",
        type: "cookie-sync-result",
        ...(response || { ok: false, error: "Extension did not return data." })
      },
      window.location.origin
    );
  });
});
