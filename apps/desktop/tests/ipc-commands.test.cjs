const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const {test} = require("node:test");

test("literal desktop UI commands are registered with Tauri", () => {
  const desktop = path.resolve(__dirname, "..");
  const main = fs.readFileSync(path.join(desktop, "src/main.rs"), "utf8");
  const handler = main.match(/tauri::generate_handler!\[([^\]]+)\]/);
  assert.ok(handler, "expected the desktop command registry in main.rs");
  const registered = new Set(handler[1].split(",").map(entry => entry.trim().split("::").pop()));
  const ui = path.join(desktop, "ui");
  const missing = [];
  for (const file of fs.readdirSync(ui, {recursive:true}).filter(file => file.endsWith(".js"))) {
    const script = fs.readFileSync(path.join(ui, file), "utf8");
    for (const [, command] of script.matchAll(/\binvoke\s*\(\s*["'](\w+)["']\s*[,)]/g)) {
      if (!registered.has(command)) missing.push(file + " calls " + command);
    }
  }
  assert.deepEqual(missing, []);
});
