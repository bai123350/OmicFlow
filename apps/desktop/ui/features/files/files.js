"use strict";

(() => {
  const get = name => document.getElementById(`files-${name}`);
  const pane = get("pane");
  const toggle = get("toggle");
  const hostSelect = get("host");
  const pathInput = get("path");
  const parent = get("parent");
  const filter = get("filter");
  const list = get("list");
  const preview = get("preview");
  const previewName = get("preview-name");
  const previewContent = get("preview-content");
  const chat = document.getElementById("chat-log");
  const question = document.getElementById("chat-question");
  const locale = window.KagentLocale;
  const fleet = window.KagentFleet;
  const invoke = (command, args) => window.KagentNavigation.invoke(command, args);
  const compact = matchMedia("(max-width: 999px)");
  const directories = new Map();
  let project = history.state?.project?.path ?? null;
  let host = "";
  let directory = null;
  let selected = null;
  let listingRequest = 0;
  let previewRequest = 0;
  const notices = new Map();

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
    list.querySelector('[aria-pressed="true"]')?.setAttribute("aria-pressed", "false");
    preview.hidden = true;
    previewName.textContent = "";
    previewName.removeAttribute("title");
    previewContent.replaceChildren();
    notice("preview-status");
    notice("copy-status");
  }

  function syncHosts() {
    const hosts = fleet.nodes().filter(node => !node.local).map(node => node.host);
    if (hosts.length !== hostSelect.options.length - 1 || hosts.some((alias, i) => alias !== hostSelect.options[i + 1].value)) {
      for (const [alias] of directories) {
        if (alias && !hosts.includes(alias)) directories.delete(alias);
      }
      hostSelect.replaceChildren(hostSelect.options[0], ...hosts.map(alias => {
        const option = new Option(alias, alias);
        option.translate = false;
        return option;
      }));
    }
    if (hostSelect.value !== host) hostSelect.value = host;
    if (hostSelect.selectedIndex >= 0) return;
    host = hostSelect.value = "";
    void browse();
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

  function renderEntries() {
    if (!directory) return;
    const term = filter.value.trim().toLocaleLowerCase();
    const formatDate = new Intl.DateTimeFormat(locale.language, {dateStyle:"short", timeStyle:"short"});
    const formatNumber = new Intl.NumberFormat(locale.language, {maximumFractionDigits:1});
    const previous = list.contains(document.activeElement) ? document.activeElement.dataset.path : null;
    let focused;
    const rows = [];
    for (const entry of directory.entries) {
      if (term && !entry.name.toLocaleLowerCase().includes(term)) continue;
      const row = document.createElement("li");
      const button = document.createElement("button");
      const icon = document.createElement("span");
      const labels = document.createElement("span");
      const name = document.createElement("span");
      const meta = document.createElement("small");
      const folder = entry.kind === "directory";
      button.type = "button";
      button.className = "file-entry";
      button.dataset.path = entry.path;
      button.title = entry.path;
      button.translate = false;
      button.tabIndex = -1;
      if (!folder) button.setAttribute("aria-pressed", String(selected?.path === entry.path));
      button.addEventListener("click", () => folder ? browse(entry.path) : showPreview(entry, button));
      icon.className = folder ? "file-icon folder-icon" : "file-icon";
      icon.setAttribute("aria-hidden", "true");
      if (folder) button.setAttribute("aria-label", locale.text(`文件夹 ${entry.name}`, `Folder ${entry.name}`));
      name.className = "file-name";
      name.textContent = entry.name;
      meta.className = "file-meta";
      meta.textContent = metadata(entry, formatDate, formatNumber);
      labels.append(name, meta);
      button.append(icon, labels);
      row.append(button);
      rows.push(row);
      if (entry.path === previous) focused = button;
    }
    const first = focused ?? rows[0]?.firstElementChild;
    if (first) first.tabIndex = 0;
    list.replaceChildren(...rows);
    focused?.focus({preventScroll:true});
    if (directory.truncated) notice("status", "目录条目超过显示上限，筛选仅在已加载条目中查找。", "This folder exceeds the display limit. Filtering searches the loaded entries.");
    else if (!rows.length && term) notice("status", "当前目录没有匹配的文件。", "No matching files in this folder.");
    else if (!rows.length) notice("status", "此文件夹为空。", "This folder is empty.");
    else notice("status");
  }

  async function browse(path = directories.get(host) ?? (host ? null : project)) {
    const requestedHost = host;
    const request = ++listingRequest;
    const current = () => request === listingRequest && !pane.hidden;
    directory = null;
    clearPreview();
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
      const result = await invoke("workspace_list_files", {host:requestedHost || null, path});
      if (!current()) return;
      directory = result;
      directories.set(requestedHost, result.path);
      if (pathInput.value === (path ?? "")) pathInput.value = result.path;
      parent.disabled = !result.parent;
      renderEntries();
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
    button.setAttribute("aria-pressed", "true");
    preview.hidden = false;
    previewName.textContent = entry.name;
    previewName.title = entry.path;
    previewContent.hidden = true;
    if (entry.kind !== "file") {
      notice("preview-status", "此条目无法预览。", "No preview is available for this entry.");
      return;
    }
    notice("preview-status", "正在读取预览…", "Loading preview…");
    try {
      const result = await invoke("workspace_preview_file", {host:host || null, path:entry.path});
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

  function showPane(open, restoreFocus = true) {
    if (open === !pane.hidden) return;
    const following = chat.scrollHeight - chat.clientHeight - chat.scrollTop < 4;
    pane.hidden = !open;
    toggle.setAttribute("aria-expanded", String(open));
    if (open) {
      syncHosts();
      hostSelect.focus({preventScroll:true});
      if (list.getAttribute("aria-busy") !== "true") void browse();
    } else {
      listingRequest++;
      list.removeAttribute("aria-busy");
      clearPreview();
      if (restoreFocus) toggle.focus({preventScroll:true});
    }
    if (following) chat.scrollTop = chat.scrollHeight;
  }

  toggle.addEventListener("click", () => showPane(pane.hidden));
  get("close").addEventListener("click", () => showPane(false));
  get("preview-close").addEventListener("click", () => {
    const button = list.querySelector('[aria-pressed="true"]');
    clearPreview();
    (button ?? filter).focus({preventScroll:true});
  });
  hostSelect.addEventListener("change", () => {
    host = hostSelect.value;
    void browse();
  });
  get("path-form").addEventListener("submit", event => {
    event.preventDefault();
    void browse(pathInput.value || (host ? null : project));
  });
  get("refresh").addEventListener("click", () => browse(pathInput.value || (host ? null : project)));
  parent.addEventListener("click", () => { if (directory?.parent) void browse(directory.parent); });
  get("pick").addEventListener("click", async () => {
    const request = listingRequest;
    try {
      const path = await invoke("select_project_folder", {initialDirectory:directory?.path ?? project, language:locale.language});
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
    const next = {
      ArrowDown:buttons[index + 1], ArrowUp:buttons[index - 1],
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
    if (!selected) return;
    const location = host || locale.text("本机", "This computer");
    const label = locale.text(`文件路径（${location}）`, `File path (${location})`);
    const separator = question.value.length ? (question.value.endsWith("\n") ? "\n" : "\n\n") : "";
    question.setRangeText(`${separator}${label}\n${selected.path}`, question.value.length, question.value.length, "end");
    question.dispatchEvent(new Event("input", {bubbles:true}));
    if (compact.matches) showPane(false, false);
    question.focus({preventScroll:true});
  });
  document.addEventListener("keydown", event => {
    if (event.key !== "Escape" || event.defaultPrevented || pane.hidden || document.querySelector("dialog[open]")) return;
    if (!pane.contains(event.target) && event.target !== toggle && event.target !== document.body) return;
    event.preventDefault();
    showPane(false);
  });
  document.addEventListener("kagent:fleet-updated", () => { if (!pane.hidden) syncHosts(); });
  document.addEventListener("kagent:workspace-left", () => showPane(false, false));
  document.addEventListener("kagent:project-opened", event => {
    const next = event.detail?.path ?? null;
    if (project === next) return;
    project = next;
    directories.delete("");
    host = "";
    showPane(false, false);
  });
  window.addEventListener("kagent:localechange", () => {
    if (!pane.hidden) renderEntries();
    for (const [id, message] of notices) paintNotice(id, message);
  });
})();
