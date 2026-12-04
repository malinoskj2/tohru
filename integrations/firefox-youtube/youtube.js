function playback() {
  const url = new URL(location.href);
  const id = url.pathname === "/watch"
    ? url.searchParams.get("v")
    : url.pathname.match(/^\/(?:shorts|live)\/([\w-]{11})\/?$/)?.[1];
  if (!/^[\w-]{11}$/.test(id ?? "")) return null;

  const player = url.pathname.startsWith("/shorts/")
    ? document.querySelector("ytd-reel-video-renderer[is-active]")
    : document.querySelector("#movie_player");
  const video = player?.querySelector("video");
  if (!video || !Number.isFinite(video.currentTime) || player.closest(".ad-showing")) return null;

  const isWatch = url.pathname === "/watch";
  const watch = document.querySelector("ytd-watch-flexy");
  if (isWatch && watch?.getAttribute("video-id") !== id) return null;
  const title = (isWatch
    ? watch.querySelector("#title h1")?.textContent
    : player.querySelector("h2")?.textContent)
    ?.trim() || document.title.replace(/\s*-\s*YouTube$/, "").trim();
  const channel = (isWatch
    ? watch.querySelector("#owner ytd-channel-name a")?.textContent
    : player.querySelector("ytd-channel-name a")?.textContent)?.trim() ?? "";
  if (!title) return null;

  return {
    id,
    title: title.slice(0, 256),
    channel: channel.slice(0, 128),
    position_ms: Math.round(video.currentTime * 1000),
    paused: video.paused || video.ended,
    rate_milli: video.seeking || video.readyState < 3 ? 0 : Math.round(video.playbackRate * 1000),
  };
}

browser.runtime.onMessage.addListener(message => {
  if (message === "tohru-playback") return Promise.resolve(playback());
});

for (const event of ["playing", "waiting", "pause", "seeked", "ratechange", "loadedmetadata", "ended"]) {
  document.addEventListener(event, ({ target }) => {
    if (target instanceof HTMLVideoElement) notify();
  }, true);
}
document.addEventListener("yt-navigate-finish", notify);

function notify() {
  browser.runtime.sendMessage("tohru-playback-changed").catch(() => {});
}

notify();
