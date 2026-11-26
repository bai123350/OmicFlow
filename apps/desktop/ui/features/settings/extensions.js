"use strict";

(() => {
  const get = id => document.getElementById(id);
  const auto = get("extensions-auto");
  const reload = get("extensions-refresh");
  const kinds = ["mcp", "skills"];
  const preference = "kagent.preferences.extensionAutoRefresh";
  const interval = 5000;
  let current;
  let reading = false;
  let timer;

  try {
    auto.checked = localStorage.getItem(preference) !== "off";
  } catch { /* User preferences can still be applied to this window. */ }

  function schedule() {
    clearTimeout(timer);
    if (auto.checked && current && !reading) timer = setTimeout(refresh, interval);
  }

  function showStatus() {
    reload.disabled = !current || reading;
    get("extensions-checked").textContent = !current ? "请先打开项目" :
      reading ? "正在检查…" : current.checkedAt ? "最近检查 " + current.checkedAt.toLocaleTimeString() : "等待检查";
  }

  function renderGroup(kind) {
    const group = current?.[kind];
    const error = get("extensions-" + kind + "-error");
    error.textContent = group?.error || "";
    error.hidden = !error.textContent;
    const list = get("extensions-" + kind + "-list");
    const entries = (group?.names || []).map(name => {
      const item = document.createElement("li");
      item.textContent = name;
      if (kind === "skills") {
        const path = document.createElement("code");
        path.textContent = ".agents/skills/" + name + "/SKILL.md";
        item.append(path);
      }
      return item;
    });
    if (group?.names && !entries.length) {
      const empty = document.createElement("li");
      empty.textContent = kind === "mcp" ? "没有已配置的 MCP 服务" : "没有已发现的技能包";
      entries.push(empty);
    }
    list.replaceChildren(...entries);
  }

  function renderBuiltins() {
    get("extensions-pubmed").textContent = current?.pubmedUrl ? "PubMed · " + current.pubmedUrl : "";
    const skills = (current?.builtinSkills || []).map(skill => {
      const item = document.createElement("li");
      item.textContent = skill.title + " · " + skill.description;
      return item;
    });
    get("extensions-builtin-skills").replaceChildren(...skills);
  }

  function publish() {
    renderBuiltins();
    for (const kind of kinds) renderGroup(kind);
    document.dispatchEvent(new CustomEvent("kagent:extension-inventory", {detail:current}));
  }

  function apply(target, result) {
    let changed = false;
    if (result.pubmed_url && result.pubmed_url !== target.pubmedUrl) {
      target.pubmedUrl = result.pubmed_url;
      changed = true;
    }
    if (result.builtin_skills && JSON.stringify(result.builtin_skills) !== JSON.stringify(target.builtinSkills)) {
      target.builtinSkills = result.builtin_skills;
      changed = true;
    }
    for (const kind of kinds) {
      const previous = target[kind];
      const issue = result[kind + "_error"];
      const names = issue ? previous.names : result[kind];
      const error = issue && previous.names ? issue + " 显示上次成功读取的清单。" : issue;
      if (error === previous.error && names?.length === previous.names?.length &&
          (!names || names.every((value, i) => value === previous.names[i]))) continue;
      target[kind] = {names, error};
      changed = true;
    }
    target.checkedAt = new Date();
    if (changed) publish();
  }

  async function refresh() {
    const target = current;
    if (!target || reading) return;
    clearTimeout(timer);
    reading = true;
    showStatus();
    try {
      const result = await window.__TAURI__.core.invoke("project_extensions", {projectPath:target.path});
      if (current === target) apply(target, result);
    } catch (error) {
      if (current === target) apply(target, {mcp_error:String(error), skills_error:String(error)});
    } finally {
      reading = false;
      if (current && current !== target) {
        refresh();
      } else {
        showStatus();
        schedule();
      }
    }
  }

  function openProject(path) {
    clearTimeout(timer);
    current = path ? {path, mcp:{}, skills:{}, checkedAt:null} : null;
    get("extensions-project").textContent = path || "尚未选择项目目录";
    publish();
    showStatus();
    if (current) refresh();
  }

  auto.addEventListener("change", () => {
    try {
      localStorage.setItem(preference, auto.checked ? "on" : "off");
      get("extensions-save-error").hidden = true;
    } catch {
      const error = get("extensions-save-error");
      error.textContent = "本次已生效，保存自动刷新偏好失败。";
      error.hidden = false;
    }
    if (auto.checked) refresh();
    else clearTimeout(timer);
  });
  reload.addEventListener("click", refresh);
  document.addEventListener("kagent:project-opened", event => openProject(event.detail?.path));
  document.addEventListener("kagent:workspace-left", () => openProject(null));
  document.addEventListener("kagent:settings-tab", event => {
    if (event.detail === "extensions" && auto.checked) refresh();
  });
  window.KagentExtensions = {refresh};
})();
