const HOST = "com.tohru.youtube_context";
const YOUTUBE = "https://www.youtube.com/";
let port;
let revision = 0;
let selected = null;
let lastSent;

function publish(video) {
  if (!port) {
    if (!video) return;
    const connection = browser.runtime.connectNative(HOST);
    port = connection;
    connection.onDisconnect.addListener(() => {
      if (port === connection) port = undefined;
    });
  }
  if (video === null && lastSent === null) return;
  port.postMessage({ video });
  lastSent = video;
}

async function refresh() {
  const request = ++revision;
  try {
    const [tab] = await browser.tabs.query({ active: true, lastFocusedWindow: true });
    if (request !== revision) return;
    const key = tab && !tab.incognito && tab.url?.startsWith(YOUTUBE)
      ? JSON.stringify([tab.id, tab.url])
      : null;
    if (key !== selected) {
      selected = key;
      publish(null);
    }
    if (key === null) return;
    const video = await browser.tabs.sendMessage(tab.id, "tohru-playback", { frameId: 0 });
    if (request === revision) publish(video);
  } catch {
    if (request === revision) publish(null);
  }
}

browser.tabs.onActivated.addListener(refresh);
browser.tabs.onUpdated.addListener((_id, change, tab) => {
  if (tab.active && (change.url || change.status === "complete")) refresh();
});
browser.tabs.onRemoved.addListener(refresh);
browser.windows.onFocusChanged.addListener(id => {
  if (id !== browser.windows.WINDOW_ID_NONE) refresh();
});
browser.runtime.onMessage.addListener((message, sender) => {
  if (message === "tohru-playback-changed" && sender.tab?.active && sender.frameId === 0) refresh();
});

// Renew paused state too, so disconnects expire and a paused video remains queryable.
setInterval(refresh, 4000);
refresh();
