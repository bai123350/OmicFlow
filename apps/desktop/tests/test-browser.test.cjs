const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const {test} = require("node:test");
const {resolveTestBrowser} = require("./test-browser.cjs");

test("Windows selects the installed project shell or an explicit standalone shell", t => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "kagent-resolver-test-"));
  t.after(() => {
    const dir = fs.realpathSync(root);
    assert.equal(path.dirname(dir), fs.realpathSync(os.tmpdir()));
    assert.match(path.basename(dir), /^kagent-resolver-test-[\w-]+$/);
    fs.rmSync(dir, {recursive:true, force:true});
  });
  const select = chromium => resolveTestBrowser({platform:"win32", env:{CHROMIUM:chromium}, root});
  const installed = path.join(root, "target/test-browser/chrome-headless-shell-win64/chrome-headless-shell.exe");
  assert.throws(() => select(), error => error.message.includes(installed) && error.message.includes("CHROMIUM"));
  fs.mkdirSync(path.dirname(installed), {recursive:true});
  fs.writeFileSync(installed, "");
  assert.equal(select(), installed);
  const configured = path.join(root, "chrome-headless-shell.exe");
  assert.throws(() => select(configured), error => error.message.includes(configured));
  fs.writeFileSync(configured, "");
  assert.equal(select(configured), configured);
  for (const name of ["chrome.exe", "MSEdge.exe"]) {
    const desktop = path.join(root, name);
    fs.writeFileSync(desktop, "");
    assert.throws(() => select(desktop), /standalone.*headless/i);
  }
  assert.throws(() => select("chrome-headless-shell.exe"), /absolute/i);
});

test("non-Windows keeps an explicitly configured Chromium command", () => {
  assert.equal(resolveTestBrowser({platform:"linux", env:{CHROMIUM:"chromium"}}), "chromium");
});
