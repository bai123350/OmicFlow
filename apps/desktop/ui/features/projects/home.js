"use strict";

(() => {
  const find = id => document.getElementById(id);
  const home = find("project-home");
  const list = find("project-list");
  const homeTab = find("projects-back");
  const workspaceTab = find("workspace-tab");
  const dialog = find("project-dialog");
  const form = find("project-form");
  const name = find("project-name");
  const path = find("project-path");
  const browse = find("project-browse");
  const submit = find("project-submit");
  const invoke = (command, args) => window.__TAURI__.core.invoke(command, args);
  let mode = "create";
  let busy = false;
  let listVersion = 0;

  function message(id, content = "") {
    const box = find(id);
    box.textContent = content;
    box.hidden = !content;
  }

  function setView(view) {
    const atHome = view === "home";
    document.body.dataset.view = view;
    home.hidden = !atHome;
    find("fleet-workspace").hidden = atHome;
    homeTab.setAttribute("aria-pressed", String(atHome));
    workspaceTab.setAttribute("aria-pressed", String(!atHome));
  }

  function setBusy(value) {
    busy = value;
    for (const id of ["project-new", "project-open", "project-manual", "project-browse",
      "project-submit", "project-cancel", "project-name", "project-path"]) {
      find(id).disabled = value;
    }
    for (const row of list.querySelectorAll("button")) row.disabled = value;
    form.setAttribute("aria-busy", String(value));
  }

  function render(projects) {
    const rows = projects.map(project => {
      const row = document.createElement("button");
      row.type = "button";
      row.className = "project-row";
      row.disabled = busy;
      const info = document.createElement("span");
      info.className = "project-info";
      const title = document.createElement("strong");
      title.className = "project-title";
      title.textContent = project.name;
      const location = document.createElement("span");
      location.className = "project-path";
      location.textContent = project.path;
      info.append(title, location);
      row.append(info);
      row.title = project.path;
      row.addEventListener("click", () => openRecent(project.path, row));
      return row;
    });
    list.replaceChildren(...rows);
    find("project-empty").hidden = rows.length > 0;
  }

  async function refresh() {
    const version = ++listVersion;
    list.setAttribute("aria-busy", "true");
    message("project-error");
    try {
      const projects = await invoke("project_list");
      if (version === listVersion) render(projects);
    } catch (error) {
      if (version === listVersion) {
        find("project-empty").hidden = true;
        message("project-error", `无法读取最近项目 · ${error}`);
      }
    } finally {
      if (version === listVersion) list.setAttribute("aria-busy", "false");
    }
  }

  function enter(project) {
    if (dialog.open) dialog.close();
    const current = find("workspace-project-name");
    current.textContent = project.name;
    current.title = project.path;
    current.hidden = false;
    document.dispatchEvent(new CustomEvent("kagent:project-opened", {detail:project}));
    setView("workspace");
    if (document.activeElement === document.body || home.contains(document.activeElement)) {
      find("chat-question").focus({preventScroll:true});
    }
  }

  async function openRecent(directory, row) {
    if (busy) return;
    setBusy(true);
    message("project-error");
    try {
      enter(await invoke("project_open", {path:directory}));
    } catch (error) {
      message("project-error", `无法打开项目 · ${error}`);
    } finally {
      setBusy(false);
      if (!home.hidden && document.activeElement === document.body) row.focus();
    }
  }

  function showForm(action) {
    mode = action;
    const create = mode === "create";
    form.reset();
    find("project-name-field").hidden = !create;
    name.required = create;
    find("project-form-title").textContent = create ? "新建项目" : "打开已有项目";
    find("project-path-label").textContent = create ? "保存位置（父文件夹）" : "项目文件夹";
    submit.textContent = create ? "创建项目" : "打开项目";
    message("project-form-error");
    message("project-error");
    dialog.showModal();
    (create ? name : path).focus();
  }

  async function chooseFolder() {
    if (busy) return;
    const inForm = dialog.open;
    setBusy(true);
    message(inForm ? "project-form-error" : "project-error");
    try {
      const directory = await invoke("select_project_folder");
      if (!directory) return;
      if (inForm) path.value = directory;
      else enter(await invoke("project_open", {path:directory}));
    } catch (error) {
      message(inForm ? "project-form-error" : "project-error", `无法选择或打开文件夹 · ${error}。可手动填写路径。`);
    } finally {
      setBusy(false);
      if (dialog.open) path.focus();
      else if (!home.hidden && document.activeElement === document.body) find("project-open").focus();
    }
  }

  form.addEventListener("submit", async event => {
    event.preventDefault();
    if (busy) return;
    const directory = path.value;
    const projectName = name.value;
    setBusy(true);
    message("project-form-error");
    try {
      const project = mode === "create"
        ? await invoke("project_create", {parent:directory, name:projectName})
        : await invoke("project_open", {path:directory});
      enter(project);
    } catch (error) {
      message("project-form-error", String(error));
    } finally {
      setBusy(false);
      if (dialog.open) submit.focus();
    }
  });

  find("project-new").addEventListener("click", () => showForm("create"));
  find("project-manual").addEventListener("click", () => showForm("open"));
  find("project-open").addEventListener("click", chooseFolder);
  browse.addEventListener("click", chooseFolder);
  find("project-cancel").addEventListener("click", () => dialog.close());
  dialog.addEventListener("cancel", event => { if (busy) event.preventDefault(); });
  homeTab.addEventListener("click", () => { setView("home"); refresh(); });
  workspaceTab.addEventListener("click", () => setView("workspace"));
  setView("home");
  refresh();
})();
