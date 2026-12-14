"use strict";

(() => {
  const get = name => document.getElementById(`files-${name}`);
  const pane = get("pane");
  const pathInput = get("path");
  const parent = get("parent");
  const filter = get("filter");
  const list = get("list");
  const preview = get("preview");
  const previewName = get("preview-name");
  const previewPath = get("preview-path");
  const previewContent = get("preview-content");
  const question = document.getElementById("chat-question");
  const locale = window.KagentLocale;
  const fleet = window.KagentFleet;
  const tools = window.KagentWorkspaceTools;
  const invoke = (command, args) => window.KagentNavigation.invoke(command, args);
  const directoryScopes = new Map();
  const scopeKey = (projectPath, sessionId) => JSON.stringify([projectPath, sessionId]);
  let {projectPath:project = history.state?.project?.path ?? null, sessionId = null, host = ""} = tools.state();
  let scope = scopeKey(project, sessionId);
  let directory = null;
  const expanded = new Set();
  const branches = new Map();
  let selected = null;
  let listingRequest = 0;
  let previewRequest = 0;
  let targetLocation;
  let chatPicker = null;
  const notices = new Map();

  function setChatPicker(context) {
    chatPicker = context;
    syncInsert();
  }

  function syncInsert() {
    const insert = get("insert");
    insert.disabled = question.readOnly;
    const labels = insert.disabled ? ["对话处理中，请稍后插入", "Chat busy, insert later"]
      : chatPicker ? ["引用到草稿", "Reference in draft"] : ["插入对话", "Insert into chat"];
    insert.dataset.en = labels[1];
    insert.textContent = locale.text(...labels);
  }
  question.addEventListener("kagent:draft-lock-changed", syncInsert);
  syncInsert();

  function paintNotice(id, message) {
    const [zh, en, detail] = message;
    const element = get(id);
    element.textContent = locale.text(zh, en) + (detail ? `\n${detail}` : "");
    element.toggleAttribute("data-error", Boolean(detail));
  }

  function notice(id, zh = "", en = "", detail = "") {
    const message = [zh, en, detail];
    notices.set(id, message);
    paintNotice(id, message);
  }

  function clearPreview() {
    previewRequest++;
    selected = null;
    list.querySelector('[aria-selected="true"]')?.setAttribute("aria-selected", "false");
    if (preview.open) preview.close();
    previewName.textContent = "";
    previewPath.textContent = "";
    previewPath.removeAttribute("title");
    previewContent.replaceChildren();
    notice("preview-status");
    notice("copy-status");
  }

  function resetLocation() {
    listingRequest++;
    directory = null;
    expanded.clear();
    branches.clear();
    clearPreview();
    list.removeAttribute("aria-busy");
    list.replaceChildren();
    pathInput.value = "";
    filter.value = "";
    parent.disabled = true;
    notice("status");
  }

  function metadata(entry, formatDate, formatNumber) {
    const values = [];
    if (Number.isFinite(entry.size)) {
      const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
      const exponent = entry.size > 0 ? Math.min(units.length - 1, Math.floor(Math.log2(entry.size) / 10)) : 0;
      values.push(`${formatNumber.format(entry.size / 1024 ** exponent)} ${units[exponent]}`);
    }
    if (Number.isFinite(entry.modified) && Math.abs(entry.modified) <= 8_640_000_000_000_000) {
      values.push(formatDate.format(entry.modified));
    }
    return values.join(" · ");
  }

  const fileTypes = [
    ["markdown", "M↓", ["md", "markdown", "mdx"]],
    ["script", "Py", ["py", "pyw", "ipynb"]],
    ["script", "R", ["r", "rmd"]],
    ["javascript", "JS", ["js", "jsx", "mjs", "cjs"]],
    ["code", "TS", ["ts", "tsx"]],
    ["code", "Rs", ["rs"]],
    ["code", "<>", ["html", "htm", "xml", "vue", "css", "scss", "c", "cpp", "h", "java", "go"]],
    ["config", "{}", ["json", "jsonl", "yaml", "yml", "toml", "ini", "cfg"]],
    ["shell", ">_", ["sh", "bash", "ps1", "cmd", "bat"]],
    ["table", "▦", ["csv", "tsv", "xls", "xlsx", "parquet"]],
    ["image", "▧", ["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "tif", "tiff"]],
    ["document", "P", ["pdf"]],
    ["document", "W", ["doc", "docx", "rtf"]],
    ["archive", "Z", ["zip", "gz", "tar", "bz2", "xz", "7z", "rar"]],
    ["text", "≡", ["txt", "log"]],
  ];
  const iconsByExtension = new Map(fileTypes.flatMap(([type, glyph, extensions]) =>
    extensions.map(extension => [extension, {type, glyph}])));

  function toggleFolder(path) {
    if (expanded.has(path)) {
      expanded.delete(path);
    } else {
      expanded.add(path);
      const branch = branches.get(path);
      if (branch?.listing) loadExpanded(branch.listing);
      else {
        if (branch?.error) branches.delete(path);
        loadBranch(path);
      }
    }
    renderEntries();
  }

  async function loadBranch(path) {
    if (branches.has(path)) return;
    const branch = {};
    branches.set(path, branch);
    try {
      const result = await invoke("workspace_list_files", {host:host || null, path, projectPath:project});
      if (branches.get(path) !== branch) return;
      branch.listing = result;
      if (expanded.has(path)) loadExpanded(result);
    } catch (error) {
      if (branches.get(path) !== branch) return;
      branch.error = String(error);
    }
    renderEntries();
  }

  function loadExpanded(listing) {
    for (const entry of listing.entries) {
      if (entry.kind === "directory" && expanded.has(entry.path)) loadBranch(entry.path);
    }
  }

  function treeRows(listing, term, depth = 1, parentPath = null) {
    const rows = [];
    const siblings = [];
    for (const entry of listing.entries) {
      const open = entry.kind === "directory" && expanded.has(entry.path);
      const branch = open && branches.get(entry.path);
      const children = branch?.listing ? treeRows(branch.listing, term, depth + 1, entry.path) : [];
      if (term && !entry.name.toLocaleLowerCase().includes(term) && !children.length) continue;
      const item = {entry, depth, parentPath, open, position:siblings.length + 1};
      siblings.push(item);
      rows.push(item);
      for (const child of children) rows.push(child);
      if (open) {
        let message;
        if (branch?.error) message = locale.text("无法读取目录", "Could not read folder") + " · " + branch.error;
        else if (!branch?.listing) message = locale.text("正在读取…", "Loading…");
        else if (branch.listing.truncated) message = locale.text("仅显示部分条目", "Showing part of this folder");
        else if (!branch.listing.entries.length) message = locale.text("空文件夹", "Empty folder");
        if (message) rows.push({message, depth:depth + 1});
      }
    }
    for (const item of siblings) item.setSize = siblings.length;
    return rows;
  }

  function renderEntries() {
    if (!directory) return;
    const term = filter.value.trim().toLocaleLowerCase();
    const formatDate = new Intl.DateTimeFormat(locale.language, {dateStyle:"short", timeStyle:"short"});
    const formatNumber = new Intl.NumberFormat(locale.language, {maximumFractionDigits:1});
    const restoreFocus = list.contains(document.activeElement);
    const previous = list.querySelector('.file-entry[tabindex="0"]')?.dataset.path;
    let focused;
    const fragment = document.createDocumentFragment();
    for (const {entry, depth, parentPath, open, message, position, setSize} of treeRows(directory, term)) {
      const row = document.createElement("li");
      row.setAttribute("role", "none");
      row.style.setProperty("--file-depth", depth - 1);
      if (message) {
        row.className = "file-tree-note";
        row.textContent = message;
        fragment.append(row);
        continue;
      }
      const button = document.createElement("button");
      const chevron = document.createElement("span");
      const icon = document.createElement("span");
      const name = document.createElement("span");
      const folder = entry.kind === "directory";
      button.type = "button";
      button.className = "file-entry";
      button.dataset.path = entry.path;
      if (parentPath !== null) button.dataset.parent = parentPath;
      button.title = [entry.path, metadata(entry, formatDate, formatNumber)].filter(Boolean).join("\n");
      button.translate = false;
      button.tabIndex = -1;
      button.setAttribute("role", "treeitem");
      button.setAttribute("aria-level", depth);
      button.setAttribute("aria-posinset", position);
      button.setAttribute("aria-setsize", setSize);
      if (folder) button.setAttribute("aria-expanded", String(open));
      else button.setAttribute("aria-selected", String(selected?.path === entry.path));
      button.addEventListener("click", () => folder ? toggleFolder(entry.path) : showPreview(entry, button));
      chevron.className = "file-chevron";
      chevron.setAttribute("aria-hidden", "true");
      icon.className = folder ? "file-icon folder-icon" : "file-type-icon";
      if (!folder) {
        const extension = entry.name.match(/\.([^.]+)$/u)?.[1].toLowerCase();
        const type = entry.kind === "file" && iconsByExtension.get(extension);
        if (type) {
          icon.dataset.kind = type.type;
          icon.dataset.glyph = type.glyph;
        }
      }
      icon.setAttribute("aria-hidden", "true");
      if (folder) button.setAttribute("aria-label", locale.text(`文件夹 ${entry.name}`, `Folder ${entry.name}`));
      name.className = "file-name";
      name.textContent = entry.name;
      button.append(chevron, icon, name);
      row.append(button);
      fragment.append(row);
      if (entry.path === previous) focused = button;
    }
    const first = focused ?? fragment.querySelector(".file-entry");
    if (first) first.tabIndex = 0;
    list.replaceChildren(fragment);
    if (restoreFocus) first?.focus({preventScroll:true});
    if (directory.truncated) notice("status", "目录条目超过显示上限，筛选仅在已加载条目中查找。", "This folder exceeds the display limit. Filtering searches the loaded entries.");
    else if (!first && term) notice("status", "文件树中没有匹配项。", "No matches in the file tree.");
    else if (!first) notice("status", "此文件夹为空。", "This folder is empty.");
    else notice("status");
  }

  async function browse(path = directoryScopes.get(scope)?.get(host) ?? (host ? null : project), file = null, refresh = false) {
    const requestedScope = scope;
    const requestedHost = host;
    const request = ++listingRequest;
    const current = () => request === listingRequest;
    if (!refresh || path !== directory?.path) expanded.clear();
    branches.clear();
    directory = null;
    clearPreview();
    const previewAtStart = previewRequest;
    if (list.contains(document.activeElement)) pathInput.focus({preventScroll:true});
    list.replaceChildren();
    list.setAttribute("aria-busy", "true");
    pathInput.value = path ?? "";
    filter.value = "";
    parent.disabled = true;
    get("pick").hidden = Boolean(requestedHost);
    notice("status", "正在读取目录…", "Loading folder…");
    try {
      if (requestedHost && !await fleet.prepareFileHost(requestedHost)) throw new Error(locale.text("该服务器已移除。", "This server was removed."));
      if (!current()) return;
      const result = await invoke("workspace_list_files", {host:requestedHost || null, path, projectPath:project});
      if (!current()) return;
      directory = result;
      if (!directoryScopes.has(requestedScope)) directoryScopes.set(requestedScope, new Map());
      directoryScopes.get(requestedScope).set(requestedHost, result.path);
      if (pathInput.value === (path ?? "")) pathInput.value = result.path;
      parent.disabled = !result.parent;
      loadExpanded(result);
      renderEntries();
      if (file && !pane.hidden && previewAtStart === previewRequest) {
        const entry = result.entries.find(item => item.path === file.path) ?? file;
        const button = Array.from(list.querySelectorAll(".file-entry")).find(row => row.dataset.path === entry.path);
        button?.scrollIntoView({block:"nearest"});
        void showPreview(entry, button);
      }
    } catch (error) {
      if (current()) notice("status", "无法读取目录。", "Could not read this folder.", String(error));
    } finally {
      if (current()) list.removeAttribute("aria-busy");
    }
  }

  async function showPreview(entry, button) {
    clearPreview();
    const request = previewRequest;
    selected = entry;
    button?.setAttribute("aria-selected", "true");
    previewName.textContent = entry.name;
    const location = host ? `${host} · ${entry.path}` : entry.path;
    previewPath.textContent = location;
    previewPath.title = location;
    previewContent.hidden = true;
    preview.showModal();
    if (entry.kind !== "file") {
      notice("preview-status", "此条目无法预览。", "No preview is available for this entry.");
      return;
    }
    notice("preview-status", "正在读取预览…", "Loading preview…");
    try {
      const result = await invoke("workspace_preview_file", {host:host || null, path:entry.path, projectPath:project});
      if (request !== previewRequest) return;
      if (result.kind === "text") {
        const pre = document.createElement("pre");
        pre.translate = false;
        pre.textContent = result.content;
        previewContent.append(pre);
        previewContent.hidden = !result.content;
        if (result.truncated) notice("preview-status", "仅显示文件开头。", "Showing the beginning of the file.");
        else if (!result.content) notice("preview-status", "此文件为空。", "This file is empty.");
        else notice("preview-status");
      } else if (result.kind === "image" && /^data:image\/(?:png|jpeg|gif|webp);base64,[A-Za-z0-9+/]+=*$/.test(result.content)) {
        const image = document.createElement("img");
        image.translate = false;
        image.alt = entry.name;
        image.addEventListener("error", () => {
          if (request !== previewRequest) return;
          previewContent.hidden = true;
          notice("preview-status", "无法显示此图片。", "This image could not be displayed.");
        });
        image.src = result.content;
        previewContent.append(image);
        previewContent.hidden = false;
        notice("preview-status");
      } else {
        if (result.truncated) notice("preview-status", "文件超过预览大小上限。", "This file exceeds the preview size limit.");
        else notice("preview-status", "此文件类型暂无预览。", "Preview is unavailable for this file type.");
      }
    } catch (error) {
      if (request === previewRequest) notice("preview-status", "无法读取文件。", "Could not read this file.", String(error));
    }
  }

  function dismissPreview() {
    const button = list.querySelector('[aria-selected="true"]');
    clearPreview();
    (button ?? filter).focus({preventScroll:true});
  }
  get("preview-close").addEventListener("click", dismissPreview);
  preview.addEventListener("cancel", event => {
    event.preventDefault();
    dismissPreview();
  });
  get("path-form").addEventListener("submit", event => {
    event.preventDefault();
    void browse(pathInput.value || (host ? null : project));
  });
  get("refresh").addEventListener("click", () => browse(pathInput.value || (host ? null : project), null, true));
  parent.addEventListener("click", () => { if (directory?.parent) void browse(directory.parent); });
  get("pick").addEventListener("click", async () => {
    const request = listingRequest;
    try {
      const path = await invoke("select_project_folder", {initialDirectory:directory?.path ?? project, language:locale.language, forBrowsing:true});
      if (path && request === listingRequest && !host && !pane.hidden) await browse(path);
    } catch (error) {
      if (request === listingRequest && !pane.hidden) notice("status", "无法选择文件夹。", "Could not choose a folder.", String(error));
    }
  });
  filter.addEventListener("input", renderEntries);
  list.addEventListener("keydown", event => {
    const button = event.target.closest(".file-entry");
    if (!button) return;
    const buttons = Array.from(list.querySelectorAll(".file-entry"));
    const index = buttons.indexOf(button);
    const open = button.getAttribute("aria-expanded");
    if ((event.key === "ArrowRight" && open === "false") || (event.key === "ArrowLeft" && open === "true")) {
      event.preventDefault();
      toggleFolder(button.dataset.path);
      return;
    }
    const next = {
      ArrowDown:buttons[index + 1], ArrowUp:buttons[index - 1],
      ArrowRight:buttons[index + 1]?.dataset.parent === button.dataset.path ? buttons[index + 1] : null,
      ArrowLeft:buttons.find(item => item.dataset.path === button.dataset.parent),
      Home:buttons[0], End:buttons[buttons.length - 1],
    }[event.key];
    if (!next || !(next instanceof HTMLButtonElement)) return;
    event.preventDefault();
    button.tabIndex = -1;
    next.tabIndex = 0;
    next.focus();
  });
  list.addEventListener("focusin", event => {
    if (!event.target.matches(".file-entry")) return;
    const previous = list.querySelector('.file-entry[tabindex="0"]');
    if (previous) previous.tabIndex = -1;
    event.target.tabIndex = 0;
  });
  get("copy").addEventListener("click", async () => {
    if (!selected) return;
    const request = previewRequest;
    try {
      await navigator.clipboard.writeText(selected.path);
      if (request === previewRequest) notice("copy-status", "已复制路径。", "Path copied.");
    } catch (error) {
      if (request === previewRequest) notice("copy-status", "无法复制路径。", "Could not copy the path.", String(error));
    }
  });
  get("insert").addEventListener("click", () => {
    if (!selected || question.readOnly) return;
    if (chatPicker) {
      const {name, path} = selected;
      if (!window.KagentComposerFiles.add([{host:host || null, name, path}], chatPicker)) {
        notice("copy-status", "请先进入可编辑的对话。", "Open an editable chat first.");
        return;
      }
    } else {
      const location = host || locale.text("本机", "This computer");
      const label = locale.text(`文件路径（${location}）`, `File path (${location})`);
      const separator = question.value.length ? (question.value.endsWith("\n") ? "\n" : "\n\n") : "";
      const start = question.value.length + separator.length;
      question.setRangeText(`${separator}${label}\n${selected.path}`, question.value.length, question.value.length, "end");
      window.KagentChat?.recordDraftFile?.({host:host || null, path:selected.path, start, marker:question.value.slice(start)});
      question.dispatchEvent(new Event("input", {bubbles:true}));
    }
    clearPreview();
    if (tools.compact) tools.close({restoreFocus:false});
    question.focus({preventScroll:true});
  });

  function reveal(path, targetHost, file = null) {
    targetHost ??= "";
    if (document.body.dataset.view !== "workspace" || typeof path !== "string" || !path ||
        (targetHost && !fleet.nodes().some(node => !node.local && node.host === targetHost))) return false;
    targetLocation = {scope, path, host:targetHost, file};
    tools.open("files", {host:targetHost});
    return true;
  }

  window.KagentFiles = {
    pickForChat() {
      const {projectPath, sessionId} = tools.state();
      if (!projectPath || !Number.isSafeInteger(sessionId) || document.body.dataset.view !== "workspace") return false;
      setChatPicker({projectPath, sessionId});
      return reveal(projectPath, "");
    },
    openDirectory(path, targetHost = "") {
      if (chatPicker) setChatPicker(null);
      return reveal(path, targetHost);
    },
    openFile(path, targetHost = "") {
      if (typeof path !== "string") return false;
      const slash = targetHost ? path.lastIndexOf("/") : Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
      if (slash < 0 || slash === path.length - 1) return false;
      const rootLength = /^[A-Za-z]:[/\\]/u.test(path) && !targetHost ? 3 : 1;
      if (chatPicker) setChatPicker(null);
      return reveal(path.slice(0, Math.max(rootLength, slash)), targetHost,
        {path, name:path.slice(slash + 1), kind:"file"});
    },
  };
  document.addEventListener("kagent:tools-updated", event => {
    const {projectPath = null, sessionId = null, host:selectedHost} = event.detail;
    const nextScope = scopeKey(projectPath, sessionId);
    if (chatPicker && (scope !== nextScope || pane.hidden)) setChatPicker(null);
    if (scope !== nextScope || host !== selectedHost) {
      project = projectPath;
      scope = nextScope;
      host = selectedHost;
      resetLocation();
    }
    if (targetLocation && targetLocation.scope !== scope) targetLocation = null;
    if (pane.hidden) {
      clearPreview();
      return;
    }
    const target = targetLocation;
    targetLocation = null;
    if (target?.host === host) void browse(target.path, target.file);
    else if (!directory && !list.hasAttribute("aria-busy")) void browse();
  });
  document.addEventListener("kagent:fleet-updated", () => {
    const aliases = new Set(fleet.nodes().filter(node => !node.local).map(node => node.host));
    for (const locations of directoryScopes.values()) {
      for (const alias of locations.keys()) {
        if (alias && !aliases.has(alias)) locations.delete(alias);
      }
    }
  });
  window.addEventListener("kagent:localechange", () => {
    renderEntries();
    for (const [id, message] of notices) paintNotice(id, message);
  });
})();
