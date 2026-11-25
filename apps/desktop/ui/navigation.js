"use strict";

(() => {
  const home = document.getElementById("project-page");
  const projectName = document.getElementById("workspace-project-name");
  const composer = document.getElementById("chat-question");
  const homeRoute = "#/projects";
  const workspaceRoute = "#/workspace";

  function displayRoute() {
    const atHome = location.hash !== workspaceRoute;
    document.body.dataset.view = atHome ? "home" : "workspace";
    document.title = atHome ? "OmicFlow · 项目首页" : "OmicFlow · 科研工作台";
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
  }

  function navigate(route, project = history.state?.project ?? null) {
    history.pushState({project}, "", route);
    displayRoute();
  }

  // The project document calls the desktop IPC in the top-level WebView.
  // Keeping this window mounted also preserves in-flight replies and host subscriptions.
  window.KagentNavigation = {
    invoke: (name, args) => window.__TAURI__.core.invoke(name, args),
    openWorkspace(project) { navigate(workspaceRoute, project); },
  };
  document.getElementById("projects-back").addEventListener("click", event => {
    event.preventDefault();
    navigate(homeRoute);
  });
  window.addEventListener("popstate", displayRoute);
  if (!location.hash) history.replaceState({project:null}, "", homeRoute);
  displayRoute();
  home.src = "projects.html";
})();
