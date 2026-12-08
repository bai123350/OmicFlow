"use strict";

(() => {
  const get = id => document.getElementById(id);
  const all = selector => document.querySelectorAll(selector);
  const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
  const kinds = ["mcp", "skills"];
  const preference = "kagent.preferences.extensionAutoRefresh";
  const interval = 5000;
  const preferenceRetryDelay = 1000;
  let current;
  let reading = false;
  let timer;
  let automatic = true;
  let prefs;
  let catalogKey;
  let loadingPreferences = false;
  let preferenceRetry;
  let saving;
  let readError = "";
  const saveErrors = {mcp:"", skills:""};

  try {
    automatic = localStorage.getItem(preference) !== "off";
  } catch { /* User preferences can still be applied to this window. */ }

  function schedule() {
    clearTimeout(timer);
    if (automatic && current && !reading) timer = setTimeout(refresh, interval);
  }

  function showStatus() {
    for (const button of all("[data-extension-refresh]")) button.disabled = !current || reading;
    const status = !current ? "请先打开项目" :
      reading ? "正在检查…" : current.checkedAt ? "最近检查 " + current.checkedAt.toLocaleTimeString() : "等待检查";
    for (const item of all("[data-extension-checked]")) item.textContent = status;
  }

  function projectSkillRow(row, name, detail) {
    row.classList.add("project-skill");
    row.textContent = name;
    if (detail?.description) {
      const description = document.createElement("p");
      description.className = "project-skill-description";
      description.textContent = detail.description;
      description.translate = false;
      row.append(description);
    }
    const source = document.createElement("code");
    source.textContent = ".agents/skills/" + name + "/SKILL.md";
    row.append(source);
    if (typeof detail?.research === "boolean" && !detail.issue) {
      const usage = document.createElement("small");
      usage.textContent = detail.research ? "已声明科研用途，可参与 Agent 技能选择" : "项目清单条目";
      row.append(usage);
    }
    if (detail?.issue) {
      const issue = document.createElement("p");
      issue.className = "project-skill-issue";
      issue.textContent = detail.issue;
      row.append(issue);
    }
    return row;
  }

  function projectMcpRow(row, name, group) {
    row.textContent = name;
    if (name === "wisp-study" && typeof group?.wispMounted === "boolean") {
      const status = document.createElement("small");
      status.className = "library-summary";
      status.textContent = group.wispMounted
        ? "WispStudy 本地文献库可按需调用"
        : group.wispError || "WispStudy 已声明，挂载尚未就绪";
      row.append(" · ", status);
    } else {
      const source = document.createElement("small");
      source.textContent = "项目清单声明 · .mcp.json";
      row.append(" · ", source);
    }
    return row;
  }

  function renderGroup(kind) {
    const group = current?.[kind];
    const error = get("extensions-" + kind + "-error");
    error.textContent = group?.error || "";
    error.hidden = !error.textContent;
    const list = get("extensions-" + kind + "-list");
    const entries = (group?.names || []).map(name => {
      const item = document.createElement("li");
      item.dataset.extensionName = name;
      if (kind === "skills") return projectSkillRow(item, name, group.details?.get(name));
      return projectMcpRow(item, name, group);
    });
    if (group?.names && !entries.length) {
      const empty = document.createElement("li");
      empty.textContent = kind === "mcp" ? "没有已配置的 MCP 服务" : "没有已发现的技能包";
      entries.push(empty);
    }
    list.replaceChildren(...entries);
    filterCatalog(kind);
  }

  function filterCatalog(kind) {
    const prefix = "extensions-" + kind + "-";
    const query = get(prefix + "query").value.trim().toLocaleLowerCase();
    const scope = get(prefix + "scope").value;
    const filtered = Boolean(query) || scope !== "all";
    const showGlobal = scope !== "project";
    const showProject = scope === "all" || scope === "project";
    const group = current?.[kind];
    let globalMatches = 0;
    let visibleEnabled = 0;
    let enabled = 0;
    let projectMatches = 0;
    for (const row of get(prefix + "builtins").children) {
      const id = row.querySelector("input").dataset.extensionId;
      const stateMatches = scope === "all" || (scope === "enabled" && prefs?.enabled[id]) ||
        (scope === "disabled" && prefs?.enabled[id] === false);
      row.hidden = !stateMatches || !(id + " " + row.textContent).toLocaleLowerCase().includes(query);
      if (prefs?.enabled[id]) enabled++;
      if (!row.hidden) {
        globalMatches++;
        if (prefs?.enabled[id]) visibleEnabled++;
      }
    }
    for (const row of get(prefix + "list").children) {
      const isEntry = row.hasAttribute("data-extension-name");
      row.hidden = !showProject || (filtered && (!isEntry || !row.textContent.toLocaleLowerCase().includes(query)));
      if (isEntry && !row.hidden) projectMatches++;
    }
    get(prefix + "global").hidden = !showGlobal || (filtered && !globalMatches && !readError && !saveErrors[kind]);
    get(prefix + "project").hidden = !showProject || (filtered && !projectMatches && !group?.error);
    let status = "";
    if (filtered) {
      const count = globalMatches + projectMatches;
      if (scope === "project" && !current) status = "请先打开项目";
      else if ((showGlobal && !prefs && !readError) || (showProject && current && !group?.names && !group?.error)) {
        status = "正在读取清单…";
      } else if (!count && ((showGlobal && readError) || (showProject && group?.error))) {
        status = "已读取的清单中没有匹配项";
      } else {
        status = count ? "匹配 " + count + " 项" : "没有匹配项";
      }
    }
    const message = get(prefix + "matches");
    if (message.textContent !== status) message.textContent = status;
    const size = get(prefix + "builtins").childElementCount;
    get(prefix + "totals").textContent = prefs ? `显示 ${globalMatches} 项 · 已启用 ${enabled}/${size}` : "";
    const busy = !prefs || loadingPreferences || Boolean(saving) || Boolean(readError);
    document.querySelector(`[data-enable-visible="${kind}"]`).disabled = busy || globalMatches === visibleEnabled;
    document.querySelector(`[data-disable-visible="${kind}"]`).disabled = busy || !visibleEnabled;
  }

  function switchRow(kind, id, title, description, source, usage) {
    const row = document.createElement("article");
    row.className = "extension-card";
    const header = document.createElement("header");
    const label = document.createElement("label");
    label.textContent = title;
    const hint = document.createElement("p");
    hint.textContent = description;
    const detail = document.createElement("details");
    const summary = document.createElement("summary");
    summary.textContent = "调用方式与来源";
    const how = document.createElement("p");
    how.textContent = usage;
    const origin = document.createElement("code");
    origin.textContent = source;
    detail.append(summary, how, origin);
    const input = document.createElement("input");
    input.type = "checkbox";
    input.id = "extension-" + id;
    input.dataset.extensionId = id;
    label.htmlFor = input.id;
    input.setAttribute("aria-label", title);
    input.addEventListener("change", () => savePreference(kind, [id], input.checked, input));
    header.append(label, input);
    row.append(header, hint, detail);
    return row;
  }

  function renderPreferences() {
    const key = prefs && JSON.stringify([prefs.builtin_skills, prefs.pubmed_url, prefs.builtin_sources]);
    if (key && key !== catalogKey) {
      get("extensions-mcp-builtins").replaceChildren(
        switchRow("mcp", "pubmed", "PubMed", "检索医学与生命科学文献、读取摘要", prefs.pubmed_url, "按公开主题检索题录，也可按 PMID 读取摘要。"),
        ...(prefs.builtin_sources || []).map(source =>
          switchRow("mcp", source.id, source.title, source.description, "内置连接器 · " + source.id, "Agent 可按公开关键词检索此数据源。")));
      get("extensions-skills-builtins").replaceChildren(...prefs.builtin_skills.map(skill =>
        switchRow("skills", skill.name, skill.title, skill.description, "skills/" + skill.name + "/SKILL.md",
          skill.command ? "对话指令 · " + skill.command + "：" : "自动科研时由 Agent 按任务选择。")));
      catalogKey = key;
    }
    for (const input of all("[data-extension-id]")) {
      const id = input.dataset.extensionId;
      input.checked = saving?.ids.includes(id) ? saving.enabled : prefs?.enabled[id] === true;
      input.disabled = loadingPreferences || Boolean(saving) || Boolean(readError);
    }
    for (const kind of kinds) {
      const error = get("extensions-" + kind + "-preference-error");
      error.textContent = readError || saveErrors[kind];
      error.hidden = !error.textContent;
      filterCatalog(kind);
    }
    for (const button of all("[data-retry-extension-preferences]")) {
      button.hidden = !readError;
      button.disabled = loadingPreferences;
    }
  }

  async function readPreferences(retry = true) {
    if (loadingPreferences || saving) return;
    clearTimeout(preferenceRetry);
    loadingPreferences = true;
    renderPreferences();
    try {
      prefs = await invoke("read_extension_preferences");
      readError = "";
    } catch (error) {
      readError = "读取全局开关失败 · " + error;
      if (!prefs && retry) {
        preferenceRetry = setTimeout(() => readPreferences(false), preferenceRetryDelay);
      }
    } finally {
      loadingPreferences = false;
      renderPreferences();
      publish();
    }
  }

  async function savePreference(kind, ids, enabled, control, bulk = false) {
    if (loadingPreferences || saving || !prefs || !ids.length) return;
    const hadFocus = document.activeElement === control;
    saving = {ids, enabled};
    saveErrors[kind] = "";
    renderPreferences();
    try {
      prefs = bulk ? await invoke("set_extensions_enabled", {ids, enabled}) :
        await invoke("set_extension_enabled", {id:ids[0], enabled});
      publish();
    } catch (error) {
      saveErrors[kind] = "保存开关失败 · " + error;
    } finally {
      saving = null;
      renderPreferences();
      const scope = get("extensions-" + kind + "-scope");
      if (hadFocus && scope.getClientRects().length &&
          (document.activeElement === document.body || document.activeElement === control)) {
        (control.getClientRects().length && !control.disabled ? control : scope).focus({preventScroll:true});
      }
    }
  }

  function publish() {
    for (const kind of kinds) renderGroup(kind);
    const skills = prefs?.builtin_skills || [];
    document.dispatchEvent(new CustomEvent("kagent:extension-inventory", {detail:{
      ...current, preferencesLoaded:Boolean(prefs), preferencesError:readError,
      builtinSkills:skills.filter(skill => prefs.enabled[skill.name]),
      builtinSources:(prefs?.builtin_sources || []).filter(source => prefs.enabled[source.id]),
      skillCommands:skills.map(skill => skill.command).filter(Boolean), pubmedUrl:prefs?.enabled.pubmed ? prefs.pubmed_url : null,
    }}));
  }

  function sameSkillDetail(first, second) {
    return first?.research === second?.research && (first?.description ?? null) === (second?.description ?? null) &&
      (first?.issue ?? null) === (second?.issue ?? null);
  }

  function apply(target, result) {
    let changed = false;
    for (const kind of kinds) {
      const previous = target[kind];
      const issue = result[kind + "_error"];
      const names = issue ? previous.names : result[kind];
      const error = issue && previous.names ? issue + " 显示上次成功读取的清单。" : issue;
      const wispMounted = kind === "mcp" && !issue && typeof result.wisp_mounted === "boolean"
        ? result.wisp_mounted : null;
      const wispError = kind === "mcp" && !issue ? result.wisp_error ?? null : null;
      let details = previous.details;
      if (kind === "skills" && !issue) {
        const source = Array.isArray(result.skill_details)
          ? new Map(result.skill_details.map(detail => [detail.name, detail]))
          : previous.details;
        details = new Map();
        for (const name of names || []) {
          if (source?.has(name)) details.set(name, source.get(name));
        }
      }
      if (error === previous.error && wispMounted === previous.wispMounted && wispError === previous.wispError &&
          names?.length === previous.names?.length &&
          (!names || names.every((name, i) => name === previous.names[i] &&
            sameSkillDetail(details?.get(name), previous.details?.get(name))))) continue;
      target[kind] = {names, error, details, wispMounted, wispError};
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
      const result = await invoke("project_extensions", {projectPath:target.path});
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
    for (const item of all("[data-extension-project]")) item.textContent = path || "尚未选择项目目录";
    publish();
    showStatus();
    if (current) refresh();
  }

  const automaticInputs = all("[data-extension-auto]");
  for (const kind of kinds) {
    for (const [attribute, enabled] of [["data-enable-visible", true], ["data-disable-visible", false]]) {
      const button = document.querySelector(`[${attribute}="${kind}"]`);
      button.addEventListener("click", () => {
        const visible = get("extensions-" + kind + "-builtins").querySelectorAll(".extension-card:not([hidden]) input");
        const ids = [...visible].filter(input => input.checked !== enabled).map(input => input.dataset.extensionId);
        savePreference(kind, ids, enabled, button, true);
      });
    }
    const query = get("extensions-" + kind + "-query");
    query.addEventListener("input", () => filterCatalog(kind));
    query.addEventListener("keydown", event => {
      if (event.key === "Escape" && !event.isComposing && query.value) {
        event.preventDefault();
        query.value = "";
        filterCatalog(kind);
      }
    });
    get("extensions-" + kind + "-scope").addEventListener("change", () => filterCatalog(kind));
  }
  for (const input of automaticInputs) {
    input.checked = automatic;
    input.addEventListener("change", () => {
      automatic = input.checked;
      for (const other of automaticInputs) other.checked = automatic;
      let message = "";
      try { localStorage.setItem(preference, automatic ? "on" : "off"); }
      catch { message = "本次已生效，保存自动刷新偏好失败。"; }
      for (const error of all("[data-extension-save-error]")) {
        error.textContent = message;
        error.hidden = !message;
      }
      if (automatic) refresh();
      else clearTimeout(timer);
    });
  }
  for (const button of all("[data-extension-refresh]")) button.addEventListener("click", refresh);
  for (const button of all("[data-retry-extension-preferences]")) button.addEventListener("click", () => readPreferences());
  document.addEventListener("kagent:project-opened", event => {
    openProject(event.detail?.path);
    if (!prefs) readPreferences();
  });
  document.addEventListener("kagent:workspace-left", () => openProject(null));
  document.addEventListener("kagent:settings-tab", event => {
    if (kinds.includes(event.detail)) {
      readPreferences();
      if (automatic) refresh();
    }
  });
  window.KagentExtensions = {refresh, readPreferences, projectSkillRow, projectMcpRow};
  readPreferences();
})();
