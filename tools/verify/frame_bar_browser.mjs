// Decision 0094's browser check of a framed app's own top bar: this
// machine's Chromium, headless, opens a stand-in shell page that frames a
// stand-in app on the same origin and runs the web's own bar watcher
// (packages/feature-platform/src/frameBarWatch.ts, bundled with esbuild).
// Checked: a light bar found (CSS adopted: control hidden, room kept, dark
// ink, geometry), a dark bar (light ink, its background read from an
// ancestor), no bar (the top bar stays after 3 s), a route change that
// removes and brings back the bar, the app's own theme change and a
// phone's width; and the app's drawer over the bar's right end (the avatar
// covered, then shown again when it closes; a drawer on the left leaves it
// shown, as does the room the bar keeps). And the loading screen between
// apps (frameLoading.ts, with the shell's real CSS): opening two apps with
// a bar covers the whole page and never paints the shell's top bar, going
// back to a loaded one shows no screen, nor does its own route change, an
// app without a bar gets it over the frame's area only, and a bar never
// found gives the shell's top bar back after the wait. And a stand-in
// that renders its bar late as a single page application does (after the
// 3 s look, under a loading overlay, on a page that scrolls): it still
// merges, the avatar shows once the overlay goes, a scroll keeps the bar
// at the top (sticky) and the avatar shown, and a reload of the framed page
// brings the merged bar and the avatar back. Standard Node 22
// only; prints one line per check and exits 1 on a failure.
//
//     node tools/verify/frame_bar_browser.mjs [chromium]

import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { createRequire } from "node:module";

const root = join(dirname(fileURLToPath(import.meta.url)), "../..");
const pnpm = join(root, "node_modules/.pnpm");
const esbuildDir = readdirSync(pnpm).find((d) => d.startsWith("esbuild@"));
const esbuild = createRequire(import.meta.url)(join(pnpm, esbuildDir, "node_modules/esbuild"));

const watcher = join(root, "packages/feature-platform/src/frameBarWatch.ts");
const bundle = esbuild.buildSync({
  stdin: {
    contents: `
      import { BarWatch } from ${JSON.stringify(watcher)};
      const frame = document.querySelector("iframe");
      const bar = JSON.parse(document.body.dataset.bar);
      window.changes = 0;
      window.watch = new BarWatch(frame, bar, () => { window.changes += 1; });
      frame.addEventListener("load", () => {
        const h = frame.contentWindow.history;
        const push = h.pushState.bind(h);
        h.pushState = (...a) => { push(...a); window.watch.seek(); };
      });
      frame.src = document.body.dataset.src;`,
    resolveDir: root,
    loader: "ts",
  },
  bundle: true,
  write: false,
  format: "iife",
}).outputFiles[0].text;

const switcher = esbuild.buildSync({
  stdin: {
    contents: `
      import { BarWatch } from ${JSON.stringify(watcher)};
      import { FrameLoading } from ${JSON.stringify(join(dirname(watcher), "frameLoading.ts"))};
      const apps = JSON.parse(document.body.dataset.apps);
      const host = document.getElementById("app-frames");
      const frames = new Map();
      const bars = new Map();
      let shown;
      // As AppFrame's showMerged: the loading screen first, then the layout.
      const show = () => {
        const bar = shown ? bars.get(shown) : undefined;
        loading.show(shown, bar && { looking: bar.looking, found: !!bar.geometry });
        const at = bar && bar.geometry;
        document.body.classList.toggle("app-frame-merged", !!at);
        const st = document.documentElement.style;
        if (at) {
          st.setProperty("--app-frame-bar-top", at.top + "px");
          st.setProperty("--app-frame-bar-height", at.height + "px");
          st.setProperty("--app-frame-bar-right", at.right + "px");
        }
      };
      const loading = new FrameLoading(() => host, (n) => "Opening " + n, show);
      window.openApp = (id) => {
        if (shown) frames.get(shown).hidden = true;
        let f = frames.get(id);
        if (!f) {
          const app = apps[id];
          f = document.createElement("iframe");
          f.className = "app-frame";
          host.append(f);
          frames.set(id, f);
          if (app.bar) bars.set(id, new BarWatch(f, app.bar, show));
          loading.start(id, { name: app.name, bar: !!app.bar });
          f.addEventListener("load", () => {
            const h = f.contentWindow.history;
            const push = h.pushState.bind(h);
            h.pushState = (...a) => { push(...a); bars.get(id)?.seek(); };
            loading.loaded(id);
            show();
          });
          f.src = app.src;
        }
        shown = id;
        f.hidden = false;
        bars.get(id)?.measure();
        show();
      };
      // What each painted frame shows at the top bar's left end.
      window.seen = [];
      const look = () => {
        const hit = document.elementFromPoint(10, 10);
        const loader = document.querySelector(".app-frame-loader:not(.app-frame-loader--leaving)");
        seen.push({
          at: hit && hit.closest(".topbar") ? "topbar" : hit && hit.closest(".app-frame-loader") ? "loader" : hit && hit.tagName,
          loader: loader ? loader.className.replace("app-frame-loader app-frame-loader--", "") : null,
          merged: document.body.classList.contains("app-frame-merged"),
        });
        requestAnimationFrame(look);
      };
      requestAnimationFrame(look);`,
    resolveDir: root,
    loader: "ts",
  },
  bundle: true,
  write: false,
  format: "iife",
}).outputFiles[0].text;
const css = [
  "apps/web/src/shell/theme.css",
  "apps/web/src/shell/admin.css",
  "packages/feature-platform/src/platform.css",
]
  .map((f) => readFileSync(join(root, f), "utf8"))
  .join("\n");

const BAR = { selector: "header", hide: ["header .account"], room: 10 };
const shell = (src, bar = BAR) => `<!doctype html><html><body style="margin:0"
  data-bar='${JSON.stringify(bar)}' data-src="${src}">
  <iframe style="position:fixed;inset:0;width:100%;height:100%;border:0"></iframe>
  <script src="/shell.js"></script></body></html>`;
const app = (style, header) => `<!doctype html><html style="${style}"><body style="margin:0">
  ${header ? '<header style="display:flex;height:48px"><b>App</b><button class="account">Me</button></header>' : ""}
  <main>content</main>
  <script>
    window.drop = () => { document.querySelector("header").remove(); history.pushState({}, "", "?r=1"); };
    window.back = () => { document.body.insertAdjacentHTML("afterbegin",
      '<header style="display:flex;height:56px;background:#fff">x</header>'); history.pushState({}, "", "?r=2"); };
    window.drawer = (side) => document.body.insertAdjacentHTML("beforeend",
      '<aside class="drawer" style="position:fixed;top:0;' + side + ':0;width:360px;height:100%;' +
      'background:#eee;z-index:10"><button>x</button></aside>');
    window.shut = () => { for (const d of document.querySelectorAll(".drawer")) d.style.display = "none"; };
  </script></body></html>`;
const NO_HEADER = { selector: "header.never" };
// As Superset: a static bar rendered late at the top of a page that
// scrolls, under a loading overlay that leaves shortly after.
const SPA_BAR = { selector: "#main-menu", room: 10 };
const spa = `<!doctype html><html><body style="margin:0">
  <div id="app"><main style="height:3000px">content</main></div>
  <div class="loading" style="position:fixed;top:0;right:0;width:300px;height:120px;
    background:#ddd;z-index:1000"></div>
  <script>
    const late = Number(new URLSearchParams(location.search).get("late") ?? 0);
    setTimeout(() => {
      document.getElementById("app").insertAdjacentHTML("afterbegin",
        '<header id="main-menu" style="display:flex;height:61px;background:#fff"><b>BI</b></header>');
      setTimeout(() => document.querySelector(".loading").remove(), 600);
    }, late);
  </script></body></html>`;
const switchShell = `<!doctype html><html><head><link rel="stylesheet" href="/shell.css"></head>
  <body class="app-frame-open" data-apps='${JSON.stringify({
    a: { name: "Alpha", src: "/app/light?slow=400", bar: BAR },
    b: { name: "Beta", src: "/app/dark?slow=400", bar: BAR },
    n: { name: "Plain", src: "/app/none?slow=600" },
    t: { name: "Lost", src: "/app/light?slow=200", bar: NO_HEADER },
  })}'>
  <div class="admin"><div class="admin__main"><header class="topbar">
  <div class="topbar__app">Shell</div><div class="topbar__spacer"></div>
  <button class="profile-trigger">Me</button></header></div></div>
  <div id="app-frames"></div><script src="/switch.js"></script></body></html>`;
const pages = {
  "/switch.js": switcher,
  "/shell.css": css,
  "/switch": switchShell,
  "/shell.js": bundle,
  "/light": shell("/app/light"),
  "/dark": shell("/app/dark"),
  "/none": shell("/app/none"),
  "/spa": shell("/app/spa?late=3600", SPA_BAR),
  "/app/spa": spa,
  "/app/light": app("background:#fff", true),
  "/app/dark": app("background:rgb(11,14,20)", true),
  "/app/none": app("", false),
};
const server = createServer(async (req, res) => {
  const url = new URL(req.url, "http://x");
  const body = pages[url.pathname];
  await new Promise((r) => setTimeout(r, Number(url.searchParams.get("slow") ?? 0)));
  const type = url.pathname.endsWith(".js")
    ? "text/javascript"
    : url.pathname.endsWith(".css")
      ? "text/css"
      : "text/html";
  res.writeHead(body ? 200 : 404, { "content-type": type });
  res.end(body ?? "");
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const base = `http://127.0.0.1:${server.address().port}`;

const profile = mkdtempSync(join(tmpdir(), "frame-bar-"));
const chrome = spawn(process.argv[2] ?? "/usr/bin/chromium", [
  "--headless=new",
  "--no-sandbox",
  "--disable-gpu",
  "--remote-debugging-port=0",
  `--user-data-dir=${profile}`,
  "--window-size=1440,900",
  "about:blank",
]);
const cleanup = () => {
  if (chrome.exitCode === null) chrome.kill("SIGKILL");
  server.close();
  rmSync(profile, { recursive: true, force: true });
};
process.on("exit", cleanup);

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let port;
for (let i = 0; i < 100 && !port; i++) {
  await sleep(100);
  try {
    port = readFileSync(join(profile, "DevToolsActivePort"), "utf8").split("\n")[0];
  } catch {
    // Not written yet.
  }
}
const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const ws = new WebSocket(targets.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r) => ws.addEventListener("open", r));
let id = 0;
const waiting = new Map();
ws.addEventListener("message", (e) => {
  const m = JSON.parse(e.data);
  waiting.get(m.id)?.(m);
});
const send = (method, params = {}) =>
  new Promise((r) => {
    waiting.set(++id, r);
    ws.send(JSON.stringify({ id, method, params }));
  });
const js = async (expr) =>
  (await send("Runtime.evaluate", { expression: expr, returnByValue: true, awaitPromise: true }))
    .result.result.value;
const state = () =>
  js(`(() => { const f = document.querySelector("iframe").contentDocument;
    const acc = f && f.querySelector(".account"); const h = f && f.querySelector("header");
    return { geometry: watch.geometry ?? null, ink: watch.ink ?? null,
      account: acc ? getComputedStyle(acc).display : null,
      room: h ? getComputedStyle(h).paddingRight : null, covered: watch.covered }; })()`);
const inApp = (call) => js(`document.querySelector("iframe").contentWindow.${call}`);
const open = async (path) => {
  await send("Page.navigate", { url: base + path });
  await sleep(600);
};

let failed = 0;
const check = (name, ok, seen) => {
  if (!ok) failed += 1;
  console.log(`${ok ? "PASS" : "FAIL"} ${name} ${JSON.stringify(seen)}`);
};

await send("Page.enable");
await open("/light");
let s = await state();
check(
  "found: light bar",
  s.geometry?.top === 0 &&
    s.geometry?.height === 48 &&
    s.geometry?.right === 0 &&
    s.ink === "#1c1c22" &&
    s.account === "none" &&
    s.room === "160px" &&
    s.covered === false,
  s,
);

await inApp(`drawer("right")`);
await sleep(200);
s = await state();
check("drawer over the bar's right end: avatar hidden", s.covered === true, s);
await inApp("shut()");
await sleep(200);
s = await state();
check("drawer closed: avatar shown", s.covered === false && s.geometry?.height === 48, s);
await inApp(`drawer("left")`);
await sleep(200);
s = await state();
check("drawer on the left: avatar shown", s.covered === false, s);
await inApp("shut()");

await js(`document.querySelector("iframe").contentWindow.drop()`);
await sleep(300);
const during = await state();
await sleep(3200);
s = await state();
check("route change: bar gone", s.geometry === null, { during, after: s });
await js(`document.querySelector("iframe").contentWindow.back()`);
await sleep(400);
s = await state();
check("route change: bar back", s.geometry?.height === 56 && s.ink === "#1c1c22", s);

await send("Emulation.setDeviceMetricsOverride", {
  width: 700,
  height: 900,
  deviceScaleFactor: 1,
  mobile: false,
});
await sleep(400);
s = await state();
check("phone width: top bar stays", s.geometry === null, s);
await send("Emulation.clearDeviceMetricsOverride");

await open("/dark");
s = await state();
check("dark bar: light ink", s.geometry?.height === 48 && s.ink === "#f5f5f7", s);
await js(
  `document.querySelector("iframe").contentDocument.documentElement.style.background = "#fff"`,
);
await sleep(300);
s = await state();
check("app's theme change: ink again", s.ink === "#1c1c22", s);

await open("/none");
const early = await state();
await sleep(3200);
s = await state();
check("not found: top bar stays", s.geometry === null && s.account === null, { early, s });

// The loading screen between apps.
const seenSince = async (call, ms) => {
  await js(`(seen.length = 0, ${call})`);
  await sleep(ms);
  return js("seen");
};
const kinds = (list, key) => [...new Set(list.map((x) => x[key]))];
await open("/switch");
let seen = await seenSince(`openApp("a")`, 1400);
check(
  "first app with a bar: page loader, then merged, top bar never painted",
  seen[0]?.loader === "page" &&
    !kinds(seen, "at").includes("topbar") &&
    seen.at(-1).merged &&
    seen.at(-1).loader === null,
  { at: kinds(seen, "at"), loader: kinds(seen, "loader"), frames: seen.length },
);
const said = await js(`(seen.length = 0, openApp("b"), (() => {
  const l = document.querySelector(".app-frame-loader:not(.app-frame-loader--leaving)");
  return l && { role: l.getAttribute("role"), busy: l.getAttribute("aria-busy"),
    text: l.querySelector(".sr-only").textContent, name: l.querySelector(".app-frame-loader__name").textContent,
    ring: !!l.querySelector("svg .app-frame-loader__arc") }; })())`);
await sleep(1400);
seen = await js("seen");
check(
  "loader: status, busy, said and named",
  said?.role === "status" &&
    said.busy === "true" &&
    said.text === "Opening Beta" &&
    said.name === "Beta" &&
    said.ring,
  said,
);
check(
  "switch to another app with a bar: page loader, top bar never painted",
  seen[0]?.loader === "page" &&
    !kinds(seen, "at").includes("topbar") &&
    seen.at(-1).merged &&
    seen.at(-1).loader === null,
  { at: kinds(seen, "at"), loader: kinds(seen, "loader"), frames: seen.length },
);
seen = await seenSince(`openApp("a")`, 500);
check(
  "back to a loaded app: no loader, merged at once",
  kinds(seen, "loader").join() === "" && seen.every((x) => x.merged && x.at !== "topbar"),
  { at: kinds(seen, "at"), loader: kinds(seen, "loader") },
);
seen = await seenSince(
  `document.querySelector("iframe:not([hidden])").contentWindow.history.pushState({}, "", "?r=9")`,
  500,
);
check(
  "the app's own route change: no loader",
  kinds(seen, "loader").join() === "" && seen.every((x) => x.merged),
  { loader: kinds(seen, "loader") },
);
seen = await seenSince(`openApp("n")`, 1200);
check(
  "app without a bar: loader over the frame's area only, then gone",
  seen[0]?.loader === "frame" &&
    seen[0]?.at === "topbar" &&
    !kinds(seen, "loader").includes("page") &&
    seen.at(-1).loader === null &&
    !seen.at(-1).merged,
  { at: kinds(seen, "at"), loader: kinds(seen, "loader") },
);
seen = await seenSince(`openApp("t")`, 1500);
const midway = seen.at(-1);
await sleep(2400);
seen = await js("seen");
check(
  "bar never found: page loader for the wait, then the shell's top bar",
  midway.loader === "page" &&
    midway.at === "loader" &&
    seen.at(-1).loader === null &&
    seen.at(-1).at === "topbar" &&
    !seen.at(-1).merged,
  { midway, last: seen.at(-1) },
);

// A bar rendered late, as a single page application does.
await open("/spa");
await sleep(2700);
const fallback = await state();
await sleep(700);
const overlaid = await state();
await sleep(700);
s = await state();
check(
  "late bar after 3 s: merged, hidden under the loading overlay, then shown",
  fallback.geometry === null &&
    overlaid.geometry?.height === 61 &&
    overlaid.covered === true &&
    s.geometry?.height === 61 &&
    s.covered === false,
  { fallback, overlaid, s },
);
const scrolled = () =>
  js(`(() => { const w = document.querySelector("iframe").contentWindow;
    const h = w.document.querySelector("#main-menu");
    return { y: w.scrollY, position: h && getComputedStyle(h).position,
      barTop: h && h.getBoundingClientRect().top, geometry: watch.geometry ?? null,
      covered: watch.covered }; })()`);
await inApp("scrollTo(0, 800)");
await sleep(300);
let at = await scrolled();
check(
  "scrolled: the bar stays at the top (sticky), the avatar fixed and shown",
  at.y === 800 &&
    at.position === "sticky" &&
    at.barTop === 0 &&
    at.geometry?.top === 0 &&
    at.geometry?.height === 61 &&
    at.covered === false,
  at,
);
await inApp("location.reload()");
await sleep(600);
const reloading = await scrolled();
await sleep(4800);
at = await scrolled();
check(
  "reload of the framed page: merged again, the avatar shown",
  at.geometry?.top === 0 &&
    at.geometry?.height === 61 &&
    at.position === "sticky" &&
    at.barTop === 0 &&
    at.covered === false,
  { reloading, at },
);

ws.close();
// Chromium first, then its profile (it writes to it until it exits).
const exited = once(chrome, "exit");
chrome.kill();
await exited;
await sleep(500);
process.exit(failed ? 1 : 0);
