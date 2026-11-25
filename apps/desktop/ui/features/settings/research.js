"use strict";

(() => {
  const get = id => document.getElementById(id);
  const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
  const projectPath = () => history.state?.project?.path;
  let sessionId = null;

  function reportDestination() {
    get("report-export").disabled = !projectPath() || sessionId == null;
    get("report-destination").textContent = projectPath()
      ? `项目目录　${projectPath()}`
      : "从项目首页打开项目后可导出会话。";
  }
  document.addEventListener("kagent:sessions-listed", event => {
    if (sessionId !== event.detail.active) get("report-feedback").textContent = "";
    sessionId = event.detail.active;
    reportDestination();
  });
  document.addEventListener("kagent:project-opened", () => {
    get("report-feedback").textContent = "";
    sessionId = null;
    reportDestination();
  });
  document.addEventListener("kagent:workspace-left", () => { sessionId = null; });

  function setupForm(prefix, read, write) {
    const form = get(prefix + "-form");
    const fields = form.querySelector("fieldset");
    const status = get(prefix + "-feedback");
    const retry = get(prefix + "-retry");
    const reset = get(prefix + "-reset");
    let saved;
    let pending = false;

    function note(text, failed = false) {
      status.dataset.error = String(failed);
      status.textContent = text;
    }
    function lock(value) {
      pending = value;
      fields.disabled = value || !saved;
      retry.disabled = value;
      reset.disabled = value;
    }
    async function load() {
      if (pending || saved) return;
      lock(true);
      retry.hidden = true;
      note("正在读取设置…");
      try {
        saved = await invoke(`get_${prefix}_settings`);
        write(saved);
        note("");
      } catch (error) {
        saved = null;
        note("读取失败 · " + error, true);
        retry.hidden = false;
      } finally { lock(false); }
    }
    async function submit(exportSession) {
      if (!saved || pending || !form.reportValidity()) return;
      const settings = read();
      const path = projectPath();
      const session = sessionId;
      lock(true);
      try {
        if (!exportSession || Object.entries(settings).some(([key, value]) => saved[key] !== value)) {
          saved = await invoke(`save_${prefix}_settings`, {settings});
          write(saved);
        }
        if (exportSession) {
          if (!path || session == null || path !== projectPath() || session !== sessionId) {
            throw Error("当前项目或会话已切换，请重新选择后再导出。");
          }
          const result = await invoke("export_session_report", {projectPath:path, sessionId:session});
          if (path === projectPath() && session === sessionId) {
            note(`已导出 ${result.turns} 轮对话 · ${result.path}`);
          }
        } else {
          note("设置已保存。");
        }
      } catch (error) {
        note((exportSession ? "导出失败 · " : "保存失败 · ") + error, true);
      } finally { lock(false); }
    }
    form.addEventListener("submit", event => { event.preventDefault(); submit(false); });
    form.addEventListener("input", () => note(""));
    retry.addEventListener("click", load);
    reset.addEventListener("click", async () => {
      if (pending) return;
      lock(true);
      try {
        await invoke("reset_research_settings", {section:prefix});
        saved = null;
        lock(false);
        await load();
        if (saved) note("已恢复此页默认设置。");
      } catch (error) {
        note("恢复默认设置失败 · " + error, true);
        lock(false);
      }
    });
    return {load, submit};
  }

  const fromYear = get("literature-from-year");
  const toYear = get("literature-to-year");
  function checkYears() {
    toYear.setCustomValidity(fromYear.value && toYear.value && fromYear.valueAsNumber > toYear.valueAsNumber
      ? "截止年份应大于或等于起始年份。" : "");
  }
  for (const input of [fromYear, toYear]) input.addEventListener("input", checkYears);
  const iterations = get("agent-iterations");
  const searchPages = get("agent-search-pages");
  const contextSources = get("agent-context-sources");
  const standard = get("agent-standard");
  const presets = [...get("agent-form").querySelectorAll("[data-agent-budget]")];
  function showBudget() {
    for (const preset of presets) {
      preset.setAttribute("aria-pressed", String(iterations.value === preset.dataset.agentBudget));
    }
  }
  const agent = setupForm("agent", () => ({
    max_iterations:iterations.valueAsNumber,
    max_search_pages:searchPages.value === "" ? null : searchPages.valueAsNumber,
    max_context_sources:contextSources.value === "" ? null : contextSources.valueAsNumber,
  }), settings => {
    iterations.value = settings.max_iterations;
    searchPages.value = settings.max_search_pages ?? "";
    contextSources.value = settings.max_context_sources ?? "";
    standard.dataset.agentBudget = String(settings.default_max_iterations);
    standard.querySelector("small").textContent = settings.default_max_iterations + " 轮";
    showBudget();
    document.dispatchEvent(new CustomEvent("kagent:agent-settings", {detail:settings}));
  });
  iterations.addEventListener("input", showBudget);
  for (const preset of presets) preset.addEventListener("click", () => {
    iterations.value = preset.dataset.agentBudget;
    iterations.dispatchEvent(new Event("input", {bubbles:true}));
  });
  const literature = setupForm("literature", () => ({
    rows:get("literature-rows").valueAsNumber,
    sort:get("literature-sort").value,
    work_type:get("literature-work-type").value,
    from_year:fromYear.value ? fromYear.valueAsNumber : null,
    to_year:toYear.value ? toYear.valueAsNumber : null,
  }), settings => {
    get("literature-rows").value = settings.rows;
    get("literature-sort").value = settings.sort;
    get("literature-work-type").value = settings.work_type;
    fromYear.value = settings.from_year ?? "";
    toYear.value = settings.to_year ?? "";
    checkYears();
  });
  const reports = setupForm("report", () => ({
    format:get("report-format").value,
    include_questions:get("report-questions").checked,
    include_evidence:get("report-evidence").checked,
  }), settings => {
    get("report-format").value = settings.format;
    get("report-questions").checked = settings.include_questions;
    get("report-evidence").checked = settings.include_evidence;
  });
  get("report-export").addEventListener("click", () => reports.submit(true));
  document.addEventListener("kagent:settings-tab", event => {
    if (event.detail === "agent") agent.load();
    if (event.detail === "literature") literature.load();
    if (event.detail === "reports") {
      reportDestination();
      reports.load();
    }
  });
})();
