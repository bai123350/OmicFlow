const fs = require("node:fs");
const path = require("node:path");

function resolveTestBrowser({platform = process.platform, env = process.env, root = path.resolve(__dirname, "../../..")} = {}) {
  if (platform !== "win32") {
    if (env.CHROMIUM) return env.CHROMIUM;
    throw Error("Set CHROMIUM to the Chromium executable for browser tests.");
  }
  const installed = path.join(root, "target/test-browser/chrome-headless-shell-win64/chrome-headless-shell.exe");
  const exe = env.CHROMIUM || installed;
  const instructions = "Install Chrome for Testing chrome-headless-shell (win64) at " + installed +
    " or set CHROMIUM to the absolute path of a standalone headless shell (chrome-headless-shell.exe or headless_shell.exe).";
  const shellNames = ["chrome-headless-shell.exe", "headless_shell.exe"];
  if (!path.isAbsolute(exe) || !shellNames.includes(path.basename(exe).toLowerCase())) {
    throw Error("Unsupported Windows test browser: " + exe + ". " + instructions);
  }
  if (!fs.statSync(exe, {throwIfNoEntry:false})?.isFile()) {
    throw Error("Windows test browser missing: " + exe + ". " + instructions);
  }
  if (!shellNames.includes(path.basename(fs.realpathSync(exe)).toLowerCase())) {
    throw Error("Windows test browser points to a different executable: " + exe + ". " + instructions);
  }
  return exe;
}

module.exports = {resolveTestBrowser};
