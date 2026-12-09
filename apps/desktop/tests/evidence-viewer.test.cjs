// Run with Node 20+ and Edge/Chromium (set CHROMIUM on Linux).
const assert = require("node:assert/strict");
const {spawn} = require("node:child_process");
const {createHash} = require("node:crypto");
const fs = require("node:fs/promises");
const os = require("node:os");
const path = require("node:path");
const {test} = require("node:test");
const {pathToFileURL} = require("node:url");

// Drive an actual file:// tab without starting an HTTP server or opening a
// debugging port. Chromium's debugging pipe uses NUL-delimited JSON packets.
function debuggerPipe(child) {
  const pending = new Map();
  let id = 0, buffer = "";
  const output = child.stdio[4];
  output.setEncoding("utf8");
  output.on("data", data => {
    buffer += data;
    for (let end; (end = buffer.indexOf("\0")) >= 0;) {
      const message = JSON.parse(buffer.slice(0, end));
      buffer = buffer.slice(end + 1);
      const request = pending.get(message.id);
      if (!request) continue;
      pending.delete(message.id);
      if (message.error) request.reject(Error(message.error.message));
      else request.resolve(message.result);
    }
  });
  const rejectPending = error => {
    for (const {reject} of pending.values()) reject(error);
    pending.clear();
  };
  child.on("error", rejectPending);
  child.on("exit", code => rejectPending(Error("Chromium exited: " + code)));
  return (method, params = {}, sessionId) => new Promise((resolve, reject) => {
    const next = ++id;
    pending.set(next, {resolve, reject});
    child.stdio[3].write(JSON.stringify({id:next, method, params, sessionId}) + "\0");
  });
}

test("offline evidence viewer checks real files and discards stale comparisons", {timeout:30000}, async t => {
  const template = await fs.readFile(path.join(__dirname, "../src/projects/evidence-viewer.html"), "utf8");
  assert.equal(template.split("<!-- SNAPSHOT -->").length, 2);
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "kagent-evidence-test-"));
  const profile = path.join(dir, "browser-profile");
  const exec = process.env.CHROMIUM || path.join(process.env["ProgramFiles(x86)"] || "", "Microsoft/Edge/Application/msedge.exe");
  const child = spawn(exec, ["--headless", "--no-first-run", "--disable-gpu", "--disable-background-networking",
    "--remote-debugging-pipe", "--user-data-dir=" + profile, "about:blank"], {stdio:["ignore","ignore","ignore","pipe","pipe"], windowsHide:true});
  const closed = new Promise(resolve => child.once("close", resolve));
  t.after(async () => {
    child.kill();
    await closed;
    const cleanup = await fs.realpath(dir);
    assert.equal(path.dirname(cleanup), await fs.realpath(os.tmpdir()));
    assert.match(path.basename(cleanup), /^kagent-evidence-test-[\w-]+$/);
    await fs.rm(cleanup, {recursive:true,force:true,maxRetries:15,retryDelay:200});
  });
  const command = debuggerPipe(child);
  const hash = value => createHash("sha256").update(value).digest("hex");
  const before = hash("original measurements");
  const after = hash("revised measurements");
  const file = path.join(dir, "measurements.tsv");
  const page = path.join(dir, "evidence.html");
  const controls = `<fieldset id="file-check"><select id="recorded-file">
    <option value="${before}">A</option><option value="${after}">B</option></select>
    <code id="recorded-hash"></code>
    <input id="local-file" type="file"><input id="observed-hash" type="text"><output id="comparison"></output></fieldset>`;
  await fs.writeFile(page, template.replace("<!-- SNAPSHOT -->", controls));
  const {targetId} = await command("Target.createTarget", {url:pathToFileURL(page).href});
  const {sessionId} = await command("Target.attachToTarget", {targetId, flatten:true});
  const send = (method, params) => command(method, params, sessionId);
  const evaluate = async expression => {
    const reply = await send("Runtime.evaluate", {expression, awaitPromise:true, returnByValue:true});
    if (reply.exceptionDetails) throw Error(reply.exceptionDetails.exception?.description || reply.exceptionDetails.text);
    return reply.result.value;
  };
  const waitFor = async expression => {
    const until = Date.now() + 4000;
    while (Date.now() < until) {
      if (await evaluate(expression)) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    assert.fail("Browser condition timed out: " + expression);
  };
  const state = 'document.querySelector("#comparison")?.dataset.state';
  await waitFor(state + ' === "idle"');
  assert.equal(await evaluate("location.protocol"), "file:");
  assert.equal(await evaluate('document.querySelector("#recorded-hash").textContent'), before);
  const {root} = await send("DOM.getDocument");
  const {nodeId} = await send("DOM.querySelector", {nodeId:root.nodeId, selector:"#local-file"});
  const chooseFile = () => send("DOM.setFileInputFiles", {nodeId, files:[file]});
  const chooseRecord = index => evaluate(`document.querySelector("#recorded-file").selectedIndex=${index};
    document.querySelector("#recorded-file").dispatchEvent(new Event("change"))`);
  const paste = value => evaluate(`document.querySelector("#observed-hash").value=${JSON.stringify(value)};
    document.querySelector("#observed-hash").dispatchEvent(new Event("input"))`);

  await fs.writeFile(file, "original measurements");
  await chooseFile();
  await waitFor(state + ' === "match"');
  await fs.writeFile(file, "revised measurements");
  await chooseRecord(0);
  await chooseFile();
  await waitFor(state + ' === "changed"');
  await chooseRecord(1);
  assert.equal(await evaluate(state), "idle");
  assert.equal(await evaluate('document.querySelector("#recorded-hash").textContent'), after);
  await chooseFile();
  await waitFor(state + ' === "match"');
  await paste("sha256: " + after);
  assert.equal(await evaluate(state), "unavailable");
  await paste(after.toUpperCase());
  assert.equal(await evaluate(state), "match");

  // Delay a real read in progress. Its late completion must leave the result
  // from the newly selected record and its independently pasted hash intact.
  await evaluate(`const read = File.prototype.arrayBuffer;
    File.prototype.arrayBuffer = async function() {
      const bytes = await read.call(this);
      await new Promise(resolve => { window.releaseRead = resolve; });
      return bytes;
    };`);
  await chooseFile();
  await waitFor('typeof window.releaseRead === "function"');
  await chooseRecord(0);
  await paste(before);
  await evaluate("window.releaseRead()");
  assert.equal(await evaluate(state), "match");
  assert.equal(await evaluate('document.querySelector("#observed-hash").value'), before);
  await fs.truncate(file, 64 * 1024 * 1024 + 1);
  await chooseFile();
  await waitFor(state + ' === "unavailable"');
  assert.match(await evaluate('document.querySelector("#comparison").value'), /64 MiB/);
});
