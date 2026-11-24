// Run with Node 20+ and Edge/Chromium (set CHROMIUM to its executable on Linux).
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const http = require("node:http");
const {spawn} = require("node:child_process");
const {test} = require("node:test");

function mockTransport() {
  localStorage.setItem("kagent.terminals.hosts.v1", JSON.stringify([{host: "node-a", helper: "/opt/kagent/probe.py"}, {host: "node-b"}]));
  window.requests = [];
  window.resourceCalls = [];
  window.released = [];
  window.turns = [{user: "已保存的问题", answer: "已保存的回复", mode: "local", evidence: []}];
  window.chatRequests = [];
  window.jobChecks = [];
  window.evidenceChecks = [];
  window.clearCount = 0;
  window.historyError = "记录文件损坏";
  window.__TAURI__ = {core: {invoke(name, args) {
    if (name === "chat_history") return window.historyError
      ? Promise.reject(window.historyError) : Promise.resolve([...window.turns]);
    if (name === "chat_clear") { window.turns = []; window.clearCount++; return Promise.resolve(); }
    if (name === "chat_send") return new Promise((resolve, reject) => window.chatRequests.push({
      question: args.question, requestId: args.requestId, reject,
      complete(turn) { window.turns.push(turn); resolve(turn); },
    }));
    if (name === "chat_jobs") return new Promise((resolve, reject) => window.jobChecks.push({resolve, reject}));
    if (name === "chat_job_evidence") return new Promise((resolve, reject) => window.evidenceChecks.push({...args, resolve, reject}));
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
    check(originalWatchA.helper === "/opt/kagent/probe.py", "register the host-specific helper for task dispatch");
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
    if (innerWidth < 650) {
      check(boxA.bottom <= boxB.top && boxB.right <= innerWidth, "hosts stack within a narrow window");
    } else {
      check(boxA.top === boxB.top && boxA.right <= boxB.left, "hosts should be visible side by side");
    }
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
    const composer = document.querySelector("#chat-question");
    composer.focus();
    check(document.activeElement === composer && document.querySelector("#chat-log").offsetHeight > 0,
      "adding a host must keep history visible and allow typing in the composer");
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
    await exerciseChat();
    await fetch("/report", {method: "POST", body: "ok"});
  } catch (err) {
    await fetch("/report", {method: "POST", body: String(err.stack || err)});
  }
}

async function exerciseChat() {
  const sel = selector => document.querySelector(selector);
  const check = (condition, message) => { if (!condition) throw new Error(message); };
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  const input = sel("#chat-question");
  const log = sel("#chat-log");
  const form = sel("#chat-form");
  function type(value) { input.value = value; input.dispatchEvent(new Event("input")); }
  function enter(opts = {}) {
    const key = new KeyboardEvent("keydown", {key: "Enter", bubbles: true, cancelable: true, ...opts});
    input.dispatchEvent(key);
    return key;
  }

  check(!sel("#chat-clear").hidden && !sel("#chat-reload").hidden && sel("#chat-error").textContent.includes("记录文件损坏"),
    "allow clearing or reloading even when the first attempt to read history fails");
  sel("#chat-clear").click();
  sel("#chat-cancel-clear").click();
  check(!window.clearCount && sel("#chat-confirm").hidden, "cancel recovery without erasing unreadable history");
  window.historyError = "";
  sel("#chat-reload").click();
  await settle();
  check(log.offsetHeight > 0 && log.textContent.includes("已保存的回复"), "show restored history immediately");
  type("哪台内存最多？");
  input.dispatchEvent(new CompositionEvent("compositionstart"));
  check(!enter().defaultPrevented && !window.chatRequests.length, "IME enter must not send");
  input.dispatchEvent(new CompositionEvent("compositionend"));
  check(!enter({shiftKey:true}).defaultPrevented && !window.chatRequests.length, "Shift+Enter must leave native newline");
  enter(); form.requestSubmit(); enter();
  check(window.chatRequests.length === 1 && input.readOnly, "a single in-flight chat send");
  const gridArea = sel("main");
  gridArea.scrollTop = gridArea.scrollHeight;
  check(sel("#chat-dock").getBoundingClientRect().bottom <= innerHeight + 1 &&
    sel("#chat-dock").getBoundingClientRect().top >= gridArea.getBoundingClientRect().bottom - 1,
    "composer remains visible and does not overlay the scrolling hosts");
  const first = window.chatRequests.shift();
  first.reject("记录已修改，请重新读取");
  await settle();
  check(input.value === "哪台内存最多？" && !input.readOnly && !sel("#chat-error").hidden &&
    log.querySelectorAll(".chat-turn").length === 1, "retain failed draft without inserting duplicate history");
  check(!sel("#chat-reload").hidden && !sel("#chat-reload").disabled, "reload available after failed send");
  window.turns[0].answer = "其他窗口更新了回复";
  sel("#chat-reload").click();
  await settle();
  check(log.textContent.includes("其他窗口更新了回复") && input.value === first.question, "reload latest history without losing draft");
  sel("#chat-send").click();
  const retry = window.chatRequests.shift();
  check(retry.question === first.question && retry.requestId === first.requestId && /^[0-9a-f-]{36}$/i.test(first.requestId),
    "retry reuses the original valid request ID");
  retry.complete({user: retry.question, answer: "<strong>node-b</strong>", mode:"model", evidence:[
    {host: "node-b", last_success_ms: 1700000000000, status: "采样成功", stale: true}
  ]});
  await settle();
  check(log.querySelectorAll(".chat-turn").length === 2 && !input.value &&
    log.textContent.includes("模型回复") && log.textContent.includes("<strong>node-b</strong>") &&
    !log.querySelector("strong"), "multi-turn chat, literal model text and mode");
  log.querySelector("summary").click();
  check(log.querySelector(".turn-sources").open && log.textContent.includes("样本陈旧") &&
    log.textContent.includes("采样成功") && log.textContent.includes("2023"), "source host/time/health is readable");
  type("在全部服务器的 /srv/project 执行目录巡检");
  enter();
  const dispatch = window.chatRequests.shift();
  check(dispatch.requestId !== first.requestId, "a new task receives a distinct request ID");
  dispatch.complete({user:dispatch.question, answer:"已分配两台服务器", mode:"local", request_id:dispatch.requestId, evidence:[]});
  await settle();
  const task = {operation:"op-01", host:"node-a", workdir:"/srv/project", kind:"目录巡检", state:"running",
    reason:"空闲资源满足条件", detail:"正在跟踪作业", output:"[stderr] <em>permission denied</em>", exit_code:null, request_id:dispatch.requestId};
  const peer = {...task, operation:"op-02", host:"node-b", output:"", finding_count:136};
  check(window.jobChecks.length === 1, "polls never overlap a slow backend response");
  window.jobChecks.shift().resolve([task, peer]);
  await settle();
  const jobs = sel("#chat-jobs");
  check(jobs && jobs.offsetHeight > 0 && jobs.textContent.includes("node-a") && jobs.textContent.includes("/srv/project") &&
    jobs.textContent.includes("permission denied") && jobs.textContent.includes("空闲资源满足条件") &&
    jobs.querySelector(".receipt-warning:not([hidden])") && !jobs.querySelector("em") &&
    jobs.querySelectorAll(".receipt-group").length === 1 && jobs.textContent.includes(dispatch.question) &&
    jobs.textContent.includes("node-b"), "group both assignments by the original request and display literal live errors");
  check(!window.evidenceChecks.length, "collapsed receipts must not fetch evidence");
  check(jobs.querySelector('[data-operation="op-02"] summary').textContent.includes("136 条"),
    "show all observed findings on collapsed receipt even after its error leaves the terminal tail");
  const evidence = jobs.querySelector('[data-operation="op-01"] details');
  check(evidence, "receipt should let the user open evidence for one operation");
  evidence.querySelector("summary").click();
  await settle();
  check(window.evidenceChecks.length === 1 && window.evidenceChecks[0].operation === "op-01",
    "request evidence for the selected operation only");
  window.evidenceChecks.shift().resolve({status:"tracking",detail:"",dropped:2, findings:[
    {stream:"stderr", offset:9,end:29,kind:"diagnostic",text:"<img src=x>"}]});
  await settle();
  check(evidence.textContent.includes("采集中") && evidence.textContent.includes("2 条") &&
    evidence.textContent.includes("stderr") && evidence.textContent.includes("[9, 29)") &&
    evidence.textContent.includes("<img src=x>") && !evidence.querySelector("img"), "byte range and literal evidence");
  const deadline = Date.now() + 6000;
  while (!window.jobChecks.length && Date.now() < deadline) await new Promise(resolve => setTimeout(resolve, 30));
  check(window.jobChecks.length === 1, "poll again after completion");
  window.jobChecks.shift().resolve([{...task, state:"failed", exit_code:7}, peer]);
  await settle();
  check(window.evidenceChecks.length === 1 && window.evidenceChecks[0].operation === "op-01",
    "job completion still polls open incomplete evidence");
  window.evidenceChecks.shift().resolve({status:"complete", detail:"", dropped:0, findings:[]});
  await settle();
  check(evidence.textContent.includes("采集完成") && evidence.textContent.includes("尚无关键输出"), "complete empty evidence");
  check(jobs.textContent.includes("失败") && jobs.textContent.includes("退出码 7") &&
    input.getBoundingClientRect().bottom <= innerHeight && log.offsetHeight > 0,
    "closing receipt does not cover conversation or input");
  sel("#chat-clear").click();
  sel("#chat-cancel-clear").click();
  check(window.clearCount === 0 && log.querySelectorAll(".chat-turn").length === 3, "cancel clear preserves history");
  sel("#chat-clear").click();
  sel("#chat-do-clear").click();
  await settle();
  check(window.clearCount === 1 && !window.turns.length && !log.querySelector(".chat-turn") &&
    log.offsetHeight > 0 && jobs.textContent.includes("op-02") && !jobs.textContent.includes("op-01"),
    "clearing preserves the visible conversation area and ongoing assignments");
}

async function runConsoleRegression(windowSize) {
  const ui = path.join(__dirname, "../ui");
  const exe = process.env.CHROMIUM || path.join(process.env["ProgramFiles(x86)"] || "", "Microsoft/Edge/Application/msedge.exe");
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "kagent-browser-test-"));
  const sources = new Map([["/app.js", ["text/javascript", "app.js"]], ["/chat.js", ["text/javascript", "chat.js"]], ["/style.css", ["text/css", "style.css"]]]);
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
      res.end(html.replace("<head>", `<head><script>(${mockTransport})(); ${exerciseChat}; document.addEventListener('DOMContentLoaded',${exercise});</script>`));
    } else if (sources.has(req.url)) {
      const [mime, file] = sources.get(req.url);
      res.setHeader("Content-Type", mime);
      res.end(fs.readFileSync(path.join(ui, file)));
    } else { res.writeHead(404); res.end(); }
  });
  await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
  const child = spawn(exe, ["--headless", "--disable-gpu", "--no-first-run", `--window-size=${windowSize}`,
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
}

test("desktop console keeps simultaneous terminals and Agent chat interactive", () => runConsoleRegression("1200,820"));
test("narrow console keeps stacked terminals and Agent composer accessible", () => runConsoleRegression("580,720"));
test("minimum window keeps conversation, task receipts and composer in view", () => runConsoleRegression("560,440"));
