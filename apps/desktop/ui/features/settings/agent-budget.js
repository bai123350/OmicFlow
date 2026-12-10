"use strict";

(() => {
  const get = id => document.getElementById("agent-" + id);
  const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
  const scope = get("scope");
  const fields = get("form").querySelector("fieldset");
  const iterations = get("iterations");
  const pages = get("search-pages");
  const sources = get("context-sources");
  const reset = get("reset");
  const save = get("save");
  const retry = get("retry");
  const presets = fields.querySelectorAll("[data-agent-budget]");
  let project = null;
  let generation = 0;
  let writing = false;
  let loaded = false;

  function note(text, failed = false) {
    get("feedback").textContent = text;
    get("feedback").dataset.error = String(failed);
  }
  function path() {
    return scope.value === "project" ? project?.path : null;
  }
  function showPresets() {
    for (const button of presets) {
      button.setAttribute("aria-pressed", String(iterations.value === button.dataset.agentBudget));
    }
  }
  function display(settings) {
    iterations.value = settings.max_iterations;
    pages.value = settings.max_search_pages ?? "";
    sources.value = settings.max_context_sources ?? "";
    get("standard").dataset.agentBudget = String(settings.default_max_iterations);
    get("standard").querySelector("small").textContent = settings.default_max_iterations + " 轮";
    showPresets();
    const projectPath = path();
    get("scope-status").textContent = projectPath
      ? projectPath + (settings.project_override ? " · 已使用项目专属设置。" : " · 沿用应用设置。保存后，本项目将单独使用下列三项预算。")
      : "用于沿用应用设置的项目和没有项目的会话。";
    loaded = true;
    fields.disabled = save.disabled = false;
    reset.disabled = Boolean(path()) && !settings.project_override;
    retry.hidden = true;
  }
  function clear() {
    generation++;
    loaded = false;
    fields.disabled = save.disabled = true;
    reset.disabled = true;
    retry.hidden = true;
    iterations.value = pages.value = sources.value = "";
    showPresets();
    reset.textContent = path() ? "恢复沿用应用设置" : "恢复默认运行设置";
    save.textContent = path() ? "保存项目专属设置" : "保存运行设置";
    get("scope-status").textContent = path() || "";
    note("");
  }
  async function load() {
    clear();
    if (writing) return;
    const ticket = generation;
    const projectPath = path();
    note("正在读取设置…");
    try {
      const settings = projectPath
        ? await invoke("get_project_agent_settings", {projectPath})
        : await invoke("get_agent_settings");
      if (ticket !== generation) return;
      display(settings);
      note("");
    } catch (error) {
      if (ticket !== generation) return;
      note("读取失败 · " + error, true);
      retry.hidden = false;
      reset.disabled = false;
    }
  }
  async function update(restore) {
    if (writing || (!restore && (!loaded || !get("form").reportValidity()))) return;
    const projectPath = path();
    const ticket = ++generation;
    const settings = {
      max_iterations:iterations.valueAsNumber,
      max_search_pages:pages.value === "" ? null : pages.valueAsNumber,
      max_context_sources:sources.value === "" ? null : sources.valueAsNumber,
    };
    writing = true;
    fields.disabled = save.disabled = scope.disabled = reset.disabled = retry.disabled = true;
    try {
      let saved;
      if (!restore) {
        saved = projectPath
          ? await invoke("save_project_agent_settings", {projectPath, settings})
          : await invoke("save_agent_settings", {settings});
      } else if (projectPath) {
        saved = await invoke("reset_project_agent_settings", {projectPath});
      } else {
        await invoke("reset_research_settings", {section:"agent"});
      }
      document.dispatchEvent(new CustomEvent("kagent:agent-settings-changed", {detail:{projectPath}}));
      if (!saved) {
        // Reset succeeded. If the fresh read fails, offer a retry before allowing edits.
        if (ticket === generation) loaded = false;
        saved = await invoke("get_agent_settings");
      }
      if (ticket === generation) {
        display(saved);
        note(restore ? "设置已恢复。" : "设置已保存。");
      }
    } catch (error) {
      if (ticket === generation) {
        note((restore ? "恢复设置失败 · " : "保存失败 · ") + error, true);
        fields.disabled = save.disabled = !loaded;
        retry.hidden = loaded;
        reset.disabled = false;
      }
    } finally {
      writing = scope.disabled = retry.disabled = false;
      if (ticket !== generation && visible()) load();
    }
  }
  function visible() {
    return document.getElementById("workspace-settings").open && !scope.closest("[data-settings-section]").hidden;
  }
  function setProject(next) {
    project = next;
    scope.options[1].disabled = !project?.path;
    if (!project?.path) scope.value = "application";
    if (visible()) load();
    else clear();
  }
  scope.addEventListener("change", load);
  retry.addEventListener("click", load);
  reset.addEventListener("click", () => update(true));
  get("form").addEventListener("submit", event => { event.preventDefault(); update(false); });
  get("form").addEventListener("input", () => note(""));
  iterations.addEventListener("input", showPresets);
  for (const button of presets) button.addEventListener("click", () => {
    iterations.value = button.dataset.agentBudget;
    iterations.dispatchEvent(new Event("input", {bubbles:true}));
  });
  document.addEventListener("kagent:settings-tab", event => {
    if (event.detail === "agent" && !loaded) load();
  });
  document.addEventListener("kagent:project-opened", event => setProject(event.detail));
  document.addEventListener("kagent:workspace-left", () => setProject(null));
})();
