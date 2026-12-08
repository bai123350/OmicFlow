"use strict";

(() => {
  const home = document.getElementById("project-page");
  const projectName = document.getElementById("workspace-project-name");
  const composer = document.getElementById("chat-question");
  const homeRoute = "#/projects";
  const workspaceRoute = "#/workspace";
  const historyKey = "kagent.navigation.last-step";
  const currentStep = () => history.state?.workspaceStep ?? 0;
  let lastStep = currentStep();
  if (Number.isInteger(history.state?.workspaceStep)) {
    try { lastStep = Math.max(lastStep, Number(sessionStorage.getItem(historyKey)) || 0); }
    catch { /* The current route still works when storage is unavailable. */ }
  }

  function rememberLastStep() {
    try { sessionStorage.setItem(historyKey, String(lastStep)); }
    catch { /* Navigation remains usable during this window session. */ }
  }

  function updateTitle() {
    const atHome = document.body.dataset.view !== "workspace";
    const zh = atHome ? "OmicFlow · 项目首页" : "OmicFlow · 科研工作台";
    const en = atHome ? "OmicFlow · Projects" : "OmicFlow · Research Workspace";
    document.title = window.KagentLocale?.text(zh, en) ?? zh;
  }

  function displayRoute() {
    const atHome = location.hash !== workspaceRoute;
    document.body.dataset.view = atHome ? "home" : "workspace";
    updateTitle();
    home.hidden = !atHome;
    if (atHome) {
      document.dispatchEvent(new Event("kagent:workspace-left"));
      home.contentWindow?.dispatchEvent(new Event("kagent:home-shown"));
      home.focus();
    } else {
      const currentProject = history.state?.project;
      projectName.hidden = !currentProject;
      projectName.textContent = currentProject?.name ?? "";
      projectName.title = currentProject?.path ?? "";
      document.dispatchEvent(new CustomEvent("kagent:project-opened", {detail:currentProject}));
      composer.focus({preventScroll:true});
    }
    document.dispatchEvent(new Event("kagent:navigation-updated"));
  }

  function navigate(route, project = history.state?.project ?? null) {
    if (route !== location.hash || project?.path !== history.state?.project?.path) {
      lastStep = currentStep() + 1;
      history.pushState({project, workspaceStep:lastStep}, "", route);
      rememberLastStep();
    }
    displayRoute();
  }

  // The project document calls the desktop IPC in the top-level WebView.
  // Keeping this window mounted also preserves in-flight replies and host subscriptions.
  window.KagentNavigation = {
    invoke: (name, args) => window.__TAURI__.core.invoke(name, args),
    openWorkspace(project) { navigate(workspaceRoute, project); },
    openHome() { navigate(homeRoute); },
    canGoBack() { return currentStep() > 0; },
    canGoForward() { return currentStep() < lastStep; },
    back() { if (currentStep() > 0) history.back(); },
    forward() { if (currentStep() < lastStep) history.forward(); },
  };
  document.getElementById("projects-back").addEventListener("click", event => {
    event.preventDefault();
    navigate(homeRoute);
  });
  window.addEventListener("popstate", displayRoute);
  window.addEventListener("kagent:localechange", updateTitle);
  if (!Number.isInteger(history.state?.workspaceStep)) {
    history.replaceState({...history.state, workspaceStep:0}, "", location.hash || homeRoute);
    rememberLastStep();
  }
  displayRoute();
  home.src = "projects.html";
})();
