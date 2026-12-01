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
// shown, as does the room the bar keeps). Standard Node 22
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

const BAR = { selector: "header", hide: ["header .account"], room: 10 };
const shell = (src) => `<!doctype html><html><body style="margin:0"
  data-bar='${JSON.stringify(BAR)}' data-src="${src}">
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
const pages = {
  "/shell.js": bundle,
  "/light": shell("/app/light"),
  "/dark": shell("/app/dark"),
  "/none": shell("/app/none"),
  "/app/light": app("background:#fff", true),
  "/app/dark": app("background:rgb(11,14,20)", true),
  "/app/none": app("", false),
};
const server = createServer((req, res) => {
  const body = pages[new URL(req.url, "http://x").pathname];
  res.writeHead(body ? 200 : 404, {
    "content-type": req.url.endsWith(".js") ? "text/javascript" : "text/html",
  });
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

ws.close();
// Chromium first, then its profile (it writes to it until it exits).
const exited = once(chrome, "exit");
chrome.kill();
await exited;
await sleep(500);
process.exit(failed ? 1 : 0);
