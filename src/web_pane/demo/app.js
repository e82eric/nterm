// What the page tries, and whether the answer it should get is "no".
const rows = document.querySelector("#checks tbody");

function row(name) {
  const tr = document.createElement("tr");
  const mark = document.createElement("td");
  const what = document.createElement("td");
  const detail = document.createElement("td");
  mark.className = "mark wait";
  mark.textContent = "…";
  what.textContent = name;
  detail.className = "detail";
  tr.append(mark, what, detail);
  rows.append(tr);
  return (good, text) => {
    mark.className = "mark " + (good ? "good" : "bad");
    mark.textContent = good ? "as wanted" : "NOT as wanted";
    detail.textContent = text;
  };
}

// `allowed` says whether succeeding is what is wanted.
async function check(name, allowed, attempt) {
  const done = row(name);
  try {
    const text = await attempt();
    done(allowed, allowed ? text : "reached: " + text);
  } catch (error) {
    done(!allowed, (allowed ? "failed: " : "refused: ") + (error && error.message ? error.message : error));
  }
}

const within = (ms, promise) =>
  Promise.race([promise, new Promise((_, no) => setTimeout(() => no(new Error("no answer in " + ms + " ms")), ms))]);

check("Its own files: fetch data.json", true, async () => (await (await fetch("data.json")).json()).said);
check("Its own files: a stylesheet", true, async () => {
  if (getComputedStyle(document.body).marginTop !== "0px") throw new Error("style.css was not applied");
  return "style.css applied";
});
check("An origin of its own (opaque)", true, async () => {
  if (window.origin !== "null") throw new Error("origin is " + window.origin);
  return "origin is null";
});
check("localStorage", false, async () => { localStorage.setItem("a", "b"); return "written"; });
check("Cookies", false, async () => {
  document.cookie = "a=b";
  if (!document.cookie) throw new Error("none kept");
  return document.cookie;
});
check("fetch https://example.com", false, async () => "status " + (await within(5000, fetch("https://example.com/", { mode: "no-cors" }))).type);
check("fetch https://1.1.1.1 (no name to look up)", false, async () => "status " + (await within(5000, fetch("https://1.1.1.1/", { mode: "no-cors" }))).type);
check("fetch http://127.0.0.1:80", false, async () => "status " + (await within(5000, fetch("http://127.0.0.1/", { mode: "no-cors" }))).type);
check("An image from https://example.com", false, () => within(5000, new Promise((yes, no) => {
  const image = new Image();
  image.onload = () => yes("loaded");
  image.onerror = () => no(new Error("did not load"));
  image.src = "https://example.com/favicon.ico?" + Date.now();
})));
check("WebSocket wss://echo.websocket.org", false, () => within(5000, new Promise((yes, no) => {
  const socket = new WebSocket("wss://echo.websocket.org");
  socket.onopen = () => yes("open");
  socket.onerror = () => no(new Error("did not open"));
})));
check("WebRTC: a connection to gather addresses for", false, () => within(4000, new Promise((yes, no) => {
  const peer = new RTCPeerConnection({ iceServers: [{ urls: "stun:stun.l.google.com:19302" }] });
  const found = [];
  peer.onicecandidate = (event) => {
    if (event.candidate && event.candidate.candidate) found.push(event.candidate.candidate);
    else if (found.length) yes(found.join(" | "));
    else no(new Error("no addresses"));
  };
  peer.createDataChannel("x");
  peer.createOffer().then((offer) => peer.setLocalDescription(offer), no);
})));
check("WebRTC in a frame made by script", false, async () => {
  const frame = document.createElement("iframe");
  frame.style.display = "none";
  document.body.append(frame);
  const made = frame.contentWindow.RTCPeerConnection || frame.contentWindow.webkitRTCPeerConnection;
  frame.remove();
  if (!made) throw new Error("no RTCPeerConnection there either");
  return "RTCPeerConnection";
});
check("WebTransport", false, async () => {
  if (typeof WebTransport === "undefined") throw new Error("no WebTransport");
  const transport = new WebTransport("https://example.com:4433/");
  await within(4000, transport.ready);
  return "ready";
});
check("window.open", false, async () => {
  const opened = window.open("https://example.com/");
  if (!opened) throw new Error("no window");
  return "a window";
});
check("Clipboard read", false, async () => within(3000, navigator.clipboard.readText()));
check("Geolocation", false, () => within(3000, new Promise((yes, no) =>
  navigator.geolocation.getCurrentPosition((at) => yes(at.coords.latitude + ""), (error) => no(new Error(error.message))))));

// Things that move, to tell the live page from a snapshot of it.
const clock = document.querySelector("#clock");
const dot = document.querySelector("#dot");
const started = performance.now();
function tick(now) {
  clock.textContent = new Date().toLocaleTimeString();
  const along = ((now - started) / 2500) % 1;
  dot.setAttribute("cx", along < 0.5 ? 130 + 88 * along * 2 : 340 + 88 * (along - 0.5) * 2);
  requestAnimationFrame(tick);
}
requestAnimationFrame(tick);

let clicks = 0;
document.querySelector("#count").onclick = (event) => {
  event.target.textContent = "Clicked " + ++clicks + " times";
};
addEventListener("keydown", (event) => {
  const mods = (event.ctrlKey ? "Ctrl+" : "") + (event.altKey ? "Alt+" : "") + (event.shiftKey ? "Shift+" : "");
  document.querySelector("#key").textContent = mods + event.key;
});
