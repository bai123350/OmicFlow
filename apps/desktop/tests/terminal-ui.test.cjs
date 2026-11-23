// Run with Node 20+ and Edge/Chromium (set CHROMIUM to its executable on Linux).
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const http = require("node:http");
const {spawn} = require("node:child_process");
const {test} = require("node:test");

function mockTransport() {
  localStorage.setItem("kagent.terminals.hosts.v1", JSON.stringify([{host: "node-a"}, {host: "node-b"}]));
  window.requests = [];
  window.resourceCalls = [];
  window.released = [];
  window.__TAURI__ = {core: {invoke(name, args) {
    if (name === "unwatch_resources") { window.released.push(args.id); return Promise.resolve(); }
    if (name === "terminal_snapshot") {
      return new Promise((resolve, reject) => window.requests.push({...args, resolve, reject}));
    }
    if (name === "watch_resources" || name === "resource_snapshot") {
      return new Promise((resolve, reject) => window.resourceCalls.push({name, ...args, resolve, reject}));
    }
    throw Error(name);
  }}};
}

async function exercise() {
  function check(condition, message) { if (!condition) throw Error(message); }
  const panel = host => document.querySelector(`.host-panel[aria-label="${host}"]`);
  const next = host => {
    const index = window.requests.findIndex(q => q.host === host);
    check(index >= 0, "No snapshot request for " + host);
    return window.requests.splice(index, 1)[0];
  };
  const job = (id, screen) => ({operation_id: id, session: "kagent-" + id, workdir: "/work", command: "echo ok", screen});
  const takeResource = (name, key) => {
    const index = window.resourceCalls.findIndex(q => q.name === name && (q.host ?? q.id) === key);
    check(index >= 0, "No " + name + " request for " + key);
    return window.resourceCalls.splice(index, 1)[0];
  };
  const sample = {
    status: "ok", last_success_ms: Date.now(), stale: false, consecutive_failures: 0, error: null,
    resources: {cpu_percent: 0, memory_total_bytes: 16 * 2 ** 30, memory_available_bytes: 3.5 * 2 ** 30, load_one: null},
  };
  try {
    const a = panel("node-a");
    const b = panel("node-b");
    const oldRequest = next("node-a");
    const originalWatchA = takeResource("watch_resources", "node-a");
    takeResource("watch_resources", "node-b").resolve(7);
    await Promise.resolve();
    takeResource("resource_snapshot", 7).resolve(sample);
    await Promise.resolve();
    check(b.querySelector(".cpu").textContent === "0.0" && !b.querySelector("progress").hidden,
      "zero CPU should be valid even while SSH terminal request is pending");
    check(b.querySelector(".mem").textContent === "3.5" && b.querySelector(".load").textContent === "—",
      "convert memory bytes to GiB and preserve missing field");
    check(document.querySelector("#healthy").textContent === "1" && a.querySelector(".cpu").textContent === "—",
      "summary and pending host");
    const boxA = a.getBoundingClientRect();
    const boxB = b.getBoundingClientRect();
    check(boxA.top === boxB.top && boxA.right <= boxB.left, "hosts should be visible side by side");
    next("node-b").resolve([job("x", "<strong>literal log</strong>"), job("y", "job two")]);
    await Promise.resolve();
    check(b.querySelector(".screen").textContent === "<strong>literal log</strong>" && !b.querySelector(".screen strong"), "untrusted terminal text");
    check(a.querySelector(".refresh").disabled, "slow host remains pending while second host displays output");
    b.querySelector("select").value = "y";
    b.querySelector("select").dispatchEvent(new Event("change"));
    check(b.querySelector(".screen").textContent === "job two", "select own job");
    b.querySelector(".refresh").click();
    next("node-b").reject("SSH offline");
    await Promise.resolve();
    check(b.querySelector(".screen").textContent === "job two" && b.dataset.state === "error", "offline last screen");
    b.querySelector(".refresh").click();
    next("node-b").resolve([]);
    await Promise.resolve();
    check(b.querySelector(".screen").textContent === "job two" && b.dataset.state === "idle", "show last screen on exit");
    a.querySelector(".remove").click();
    document.querySelector("#add").click();
    document.querySelector("#host").value = "node-a";
    document.querySelector("#connect-form").requestSubmit();
    next("node-a").resolve([job("new", "latest generation")]);
    await Promise.resolve();
    oldRequest.resolve([job("old", "stale generation")]);
    await Promise.resolve();
    check(panel("node-a").querySelector(".screen").textContent === "latest generation", "removed host response corrupted new panel");
    originalWatchA.resolve(1);
    await Promise.resolve();
    check(window.released.includes(1), "release the late subscription from removed panel");
    takeResource("watch_resources", "node-a").resolve(2);
    await Promise.resolve();
    const oldSample = takeResource("resource_snapshot", 2);
    panel("node-a").querySelector(".remove").click();
    oldSample.resolve(sample);
    await Promise.resolve();
    check(window.released.includes(2) && document.querySelector("#healthy").textContent === "1", "release and discard stale snapshot");
    document.querySelector("#add").click();
    document.querySelector("#host").value = "node-a";
    document.querySelector("#connect-form").requestSubmit();
    const saved = JSON.parse(localStorage.getItem("kagent.terminals.hosts.v1"));
    check(saved.length === 2 && saved.some(s => s.host === "node-a"), "persist host settings");
    const until = Date.now() + 5000;
    while (!window.resourceCalls.some(q => q.name === "resource_snapshot" && q.id === 7) && Date.now() < until) {
      await new Promise(resolve => setTimeout(resolve, 30));
    }
    takeResource("resource_snapshot", 7).resolve({...sample, status: "unreachable", stale: true,
      consecutive_failures: 3, error: "channel timeout"});
    await Promise.resolve();
    check(b.querySelector(".resource-state").textContent.includes("陈旧") &&
      b.querySelector(".resource-error").textContent.includes("3") &&
      b.querySelector(".mem").textContent === "3.5" &&
      document.querySelector("#attention").textContent === "1" &&
      document.querySelector("#healthy").textContent === "0", "failed samples retain and label last valid values");
    await fetch("/report", {method: "POST", body: "ok"});
  } catch (err) {
    await fetch("/report", {method: "POST", body: String(err.stack || err)});
  }
}

test("real browser renders isolated simultaneous terminal panels", async () => {
  const ui = path.join(__dirname, "../ui");
  const exe = process.env.CHROMIUM || path.join(process.env["ProgramFiles(x86)"] || "", "Microsoft/Edge/Application/msedge.exe");
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "kagent-browser-test-"));
  const sources = new Map([["/app.js", ["text/javascript", "app.js"]], ["/style.css", ["text/css", "style.css"]]]);
  let finish;
  const result = new Promise(resolve => { finish = resolve; });
  const server = http.createServer((req, res) => {
    if (req.url === "/report" && req.method === "POST") {
      let body = "";
      req.on("data", chunk => { body += chunk; });
      req.on("end", () => { res.end(); finish(body); });
    } else if (req.url === "/") {
      res.setHeader("Content-Type", "text/html; charset=utf-8");
      const html = fs.readFileSync(path.join(ui, "index.html"), "utf8");
      res.end(html.replace("<head>", `<head><script>(${mockTransport})(); document.addEventListener('DOMContentLoaded',${exercise});</script>`));
    } else if (sources.has(req.url)) {
      const [mime, file] = sources.get(req.url);
      res.setHeader("Content-Type", mime);
      res.end(fs.readFileSync(path.join(ui, file)));
    } else { res.writeHead(404); res.end(); }
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const child = spawn(exe, ["--headless", "--disable-gpu", "--no-first-run", "--window-size=1200,820",
    "--disable-background-networking", `--user-data-dir=${profile}`, `http://127.0.0.1:${server.address().port}/`],
  {stdio: "ignore", windowsHide: true});
  const closed = new Promise(resolve => child.once("close", (code) => {
    finish("Browser exited before reporting, code " + code);
    resolve();
  }));
  child.on("error", err => finish(String(err)));
  const timer = setTimeout(() => finish("Timed out waiting for browser"), 25000);
  try {
    assert.equal(await result, "ok");
  } finally {
    clearTimeout(timer);
    child.kill();
    await closed;
    server.closeAllConnections();
    server.close();
    if (path.dirname(profile) === os.tmpdir() && path.basename(profile).startsWith("kagent-browser-test-")) {
      fs.rmSync(profile, {recursive: true, force: true, maxRetries: 5, retryDelay: 100});
    }
  }
});
