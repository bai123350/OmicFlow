"use strict";

(() => {
  const list = document.getElementById("chat-file-references");
  const status = document.getElementById("chat-file-status");
  const picker = document.getElementById("chat-add-local-file");
  const question = document.getElementById("chat-question");
  const locale = window.KagentLocale;
  const tr = (zh, en) => locale.text(zh, en);
  const drafts = new Map();
  const scopeKey = ({projectPath, sessionId}) => projectPath && Number.isSafeInteger(sessionId) && sessionId > 0
    ? JSON.stringify([projectPath, sessionId]) : null;
  const identity = ({host, path}) => JSON.stringify([host || null, path]);
  let scope = null;
  let revision = 0;
  let disabled = true;
  let picking = false;
  let painted;
  let messages = [];

  function entries(context) {
    return drafts.get(scopeKey(context)) || [];
  }

  function render() {
    const owner = scope;
    const rows = owner ? entries(owner) : [];
    const key = JSON.stringify([owner && scopeKey(owner), rows, disabled, locale.language]);
    picker.disabled = disabled || picking;
    list.hidden = !rows.length;
    if (painted === key) return;
    painted = key;
    list.replaceChildren(...rows.map((entry, index) => {
      const item = document.createElement("li");
      item.className = "chat-file-reference";
      item.dataset.filePath = entry.path;
      item.dataset.fileHost = entry.host || "";
      const label = document.createElement("span");
      label.translate = false;
      label.title = [entry.host, entry.path].filter(Boolean).join(" · ");
      label.textContent = entry.host ? `${entry.host} · ${entry.name}` : entry.name;
      const remove = document.createElement("button");
      remove.className = "chat-file-remove";
      remove.type = "button";
      remove.disabled = disabled;
      remove.textContent = "×";
      remove.setAttribute("aria-label", tr(`移除文件引用 ${entry.name}`, `Remove file reference ${entry.name}`));
      remove.addEventListener("click", () => {
        if (!scope || scopeKey(scope) !== scopeKey(owner)) return;
        replace(owner, rows.filter((_, position) => position !== index));
        const rest = list.querySelectorAll(".chat-file-remove");
        (rest[Math.min(index, rest.length - 1)] || question).focus();
      });
      item.append(label, remove);
      return item;
    }));
  }

  function replace(context, files) {
    const key = scopeKey(context);
    if (!key) return;
    if (files.length) drafts.set(key, files);
    else drafts.delete(key);
    render();
    document.dispatchEvent(new Event("kagent:composer-files-updated"));
  }

  function add(files, expected) {
    if (disabled || !scope || scopeKey(scope) !== scopeKey(expected)) return false;
    const previous = entries(scope);
    const unique = new Map(previous.map(entry => [identity(entry), entry]));
    for (const {host = null, path, name} of files) {
      if (typeof path !== "string" || !path || typeof name !== "string" || !name) continue;
      const entry = {host, path, name};
      if (!unique.has(identity(entry))) unique.set(identity(entry), entry);
    }
    if (unique.size !== previous.length) replace(scope, [...unique.values()]);
    return true;
  }

  function statusMessage(...lines) {
    messages = lines;
    status.textContent = lines.map(([zh, en]) => tr(zh, en)).join("\n");
    status.hidden = !lines.length;
  }

  function sync(context, busy) {
    const current = scopeKey(context) ? context : null;
    if ((scope && scopeKey(scope)) !== (current && scopeKey(current))) {
      revision++;
      statusMessage();
    }
    scope = current;
    disabled = busy || !scope;
    render();
  }

  function message(draft, context, inline) {
    const seen = new Set(inline.map(identity));
    const references = entries(context).filter(entry => !seen.has(identity(entry)));
    return [draft, ...references.map(({host, path}) => {
      const place = host || tr("本机", "This computer");
      const label = tr(`文件路径（${place}）`, `File path (${place})`);
      const value = /[\r\n]/u.test(path) ? JSON.stringify(path) : path;
      return `${label}\n${value}`;
    })].join("\n\n");
  }

  picker.addEventListener("click", async () => {
    if (disabled || picking) return;
    const expected = scope;
    const ticket = revision;
    picking = true;
    render();
    statusMessage();
    try {
      const result = await window.KagentNavigation.invoke("select_composer_files", {...expected, language:locale.language});
      if (ticket !== revision || !add(result.files, expected)) return;
      const failed = result.failures.map(({name, error}) => [`${name} · ${error}`, `${name} · ${error}`]);
      if (failed.length) statusMessage(["以下文件未添加", "Files that could not be added"], ...failed);
      question.focus({preventScroll:true});
    } catch {
      if (ticket !== revision) return;
      statusMessage(["无法打开或导入所选文件。", "Could not select or import the files."]);
      question.focus({preventScroll:true});
    } finally {
      picking = false;
      render();
    }
  });

  window.addEventListener("kagent:localechange", () => { render(); statusMessage(...messages); });
  window.KagentComposerFiles = {sync, entries, add, message, clear:context => replace(context, [])};
})();
