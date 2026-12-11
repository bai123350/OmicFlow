"use strict";

(() => {
  if (window.parent === window) {
    window.location.replace("./index.html#/projects");
    return;
  }

  const find = id => document.getElementById(id);
  const list = find("project-list");
  const search = find("project-search");
  const workspaceTab = find("workspace-tab");
  const dialog = find("project-dialog");
  const form = find("project-form");
  const name = find("project-name");
  const path = find("project-path");
  const browse = find("project-browse");
  const submit = find("project-submit");
  const invoke = (command, args) => window.parent.KagentNavigation.invoke(command, args);
  let mode = "create";
  let busy = false;
  let listVersion = 0;
  let formVersion = 0;
  let parentEdited = false;
  let formDefault = Promise.resolve(null);
  let recentProjects = [];

  function message(id, content = "") {
    const box = find(id);
    box.textContent = content;
    box.hidden = !content;
  }

  function setBusy(value) {
    busy = value;
    workspaceTab.disabled = value;
    search.disabled = value;
    for (const id of ["project-new", "project-open", "project-manual", "project-browse",
      "project-submit", "project-cancel", "project-name", "project-path"]) {
      find(id).disabled = value;
    }
    for (const row of list.querySelectorAll("button")) row.disabled = value;
    form.setAttribute("aria-busy", String(value));
  }

  function render() {
    const query = search.value.trim().toLowerCase();
    const rows = recentProjects.filter(project =>
      !query || project.name.toLowerCase().includes(query) || project.path.toLowerCase().includes(query)
    ).map(project => {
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
      const icon = document.createElement("span");
      icon.className = "row-icon";
      icon.setAttribute("aria-hidden", "true");
      const folder = document.createElement("i");
      folder.className = "folder-icon";
      icon.append(folder);
      row.append(icon, info);
      if (project === recentProjects[0]) {
        const last = document.createElement("span");
        last.className = "recent-label";
        last.dataset.en = "Last opened";
        last.textContent = "上次打开";
        row.append(last);
      }
      const arrow = document.createElement("i");
      arrow.className = "arrow";
      arrow.setAttribute("aria-hidden", "true");
      row.append(arrow);
      row.title = project.path;
      row.addEventListener("click", () => openRecent(project.path, row));
      return row;
    });
    list.replaceChildren(...rows);
    find("project-empty").hidden = recentProjects.length > 0;
    find("project-no-match").hidden = !recentProjects.length || rows.length > 0;
  }

  async function refresh() {
    const version = ++listVersion;
    list.setAttribute("aria-busy", "true");
    message("project-error");
    try {
      const projects = await invoke("project_list");
      if (version === listVersion) {
        recentProjects = projects;
        find("project-filter").hidden = projects.length < 2;
        if (projects.length < 2) search.value = "";
        render();
      }
    } catch (error) {
      if (version === listVersion) {
        recentProjects = [];
        list.replaceChildren();
        find("project-filter").hidden = true;
        find("project-no-match").hidden = true;
        find("project-empty").hidden = true;
        message("project-error", `无法读取最近项目 · ${error}`);
      }
    } finally {
      if (version === listVersion) list.setAttribute("aria-busy", "false");
    }
  }

  function enter(project) {
    if (dialog.open) dialog.close();
    // A folder operation may finish after the user navigated back to a workspace.
    if (window.frameElement.hidden) return;
    window.parent.KagentNavigation.openWorkspace(project);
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
      if (document.hasFocus() && document.activeElement === document.body) row.focus();
    }
  }

  function showForm(action) {
    const version = ++formVersion;
    mode = action;
    const create = mode === "create";
    parentEdited = false;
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
    formDefault = create ? invoke("get_project_directory_default").then(saved => {
      const preferred = saved?.available ? saved.path : null;
      if (preferred && version === formVersion && dialog.open && !parentEdited && !path.value) {
        path.value = preferred;
      }
      return preferred;
    }).catch(() => null) : Promise.resolve(null);
  }

  path.addEventListener("input", () => { parentEdited = true; });
  dialog.addEventListener("close", () => { if (!dialog.open) formVersion++; });

  async function chooseFolder() {
    if (busy) return;
    const inForm = dialog.open;
    setBusy(true);
    message(inForm ? "project-form-error" : "project-error");
    try {
      let initial;
      if (inForm && mode === "create") {
        initial = path.value.trim();
        if (!initial && !parentEdited) initial = await formDefault;
      }
      const directory = await invoke("select_project_folder", {initialDirectory:initial, language:window.KagentLocale.language});
      if (!directory) return;
      if (inForm) path.value = directory;
      else enter(await invoke("project_open", {path:directory}));
    } catch (error) {
      message(inForm ? "project-form-error" : "project-error", `无法选择或打开文件夹 · ${error}。可手动填写路径。`);
    } finally {
      setBusy(false);
      if (dialog.open) path.focus();
      else if (document.hasFocus() && document.activeElement === document.body) find("project-open").focus();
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
  workspaceTab.addEventListener("click", () => window.parent.KagentNavigation.openWorkspace());
  find("home-settings").addEventListener("click", () => window.parent.KagentSettings.open("mcp"));
  for (const button of document.querySelectorAll("[data-home-settings]")) {
    button.addEventListener("click", () => window.parent.KagentSettings.open(button.dataset.homeSettings));
  }
  search.addEventListener("input", render);
  window.addEventListener("kagent:home-shown", () => {
    search.value = "";
    refresh();
    find("project-heading").focus();
  });
  refresh();
})();
