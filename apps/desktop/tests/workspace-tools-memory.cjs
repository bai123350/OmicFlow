module.exports = async function checkWorkspaceToolsMemory() {
  const get = id => document.getElementById(id);
  const check = (result, why) => { if (!result) throw Error(why); };
  const waitFor = async (predicate, why) => {
    for (let attempt = 0; attempt < 120; attempt++) {
      if (predicate()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(why);
  };
  const project = {name:"常用工作台", path:"C:\\Research\\ToolsMemory"};
  const otherProject = {name:"另一工作台", path:"C:\\Research\\OtherMemory"};
  const alias = "memory-fixture";
  const remoteHome = "/home/fixture";
  const remembered = "/srv/working";
  const obsolete = "/srv/late";
  const resume = "fixture.verifyToolsMemoryReload";
  const calls = [];
  let finishLate;
  const original = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "watch_resources" && args.host === alias) return 73;
    if (command === "terminal_snapshot" && args.host === alias) return [];
    if (command === "workspace_research_overview") return {tasks:[], artifacts:[], truncated:false};
    if (command === "workspace_list_files") {
      calls.push(args);
      const path = args.path || (args.host ? remoteHome : project.path);
      const entry = new Map([
        [project.path, "本机目录.txt"], [remoteHome, "远端主目录.txt"], [remembered, "已访问目录.txt"], [obsolete, "延迟响应.txt"],
      ]).get(path);
      if (!entry) return {path, parent:null, entries:[], truncated:false};
      const response = {path, parent:null, entries:[{
        name:entry, path:path + (args.host ? "/" : "\\") + entry, kind:"file", size:3, modified:null,
      }], truncated:false};
      if (path === obsolete) return new Promise(resolve => { finishLate = () => resolve(response); });
      return response;
    }
    return original(command, args);
  };

  try {
    await projectDocument();
    const pane = get("workspace-tools");
    const toggle = get("app-tools-toggle");
    const host = get("tools-host");
    const composer = get("chat-question");
    const overview = get("terminal-overview");
    const path = get("files-path");
    const tab = id => get(`tools-tab-${id}`);
    const activeTab = id => tab(id).getAttribute("aria-selected") === "true";
    const closedFiles = () => pane.hidden && activeTab("files") && host.value === "";
    const terminalMemory = () => !pane.hidden && activeTab("terminals") && host.value === alias && overview.getAttribute("aria-pressed") === "true";
    const setHost = value => {
      host.value = value;
      host.dispatchEvent(new Event("change", {bubbles:true}));
    };
    const showDirectory = (directory, entry) => waitFor(() => path.value === directory && get("files-list").textContent.includes(entry),
      `${entry} appears in ${directory}`);
    const go = directory => {
      path.value = directory;
      path.dispatchEvent(new Event("input", {bubbles:true}));
      path.form.requestSubmit();
    };
    if (sessionStorage.getItem(resume)) {
      if (document.body.dataset.view !== "workspace") window.KagentNavigation.openWorkspace(project);
      await waitFor(() => window.KagentChat.sessionId === 1 && window.fleetLoadFailed && !get("fleet-load-error").hidden,
        "a failed initial host read is reported during restoration");
      check(pane.hidden && !calls.some(call => !call.host), "the saved remote view cannot access the local project during recovery");
      await waitFor(() => window.finishFleetRestore, "the host list retries without a new connection or window reload");
      window.finishFleetRestore();
      await waitFor(terminalMemory, "a reload restores the open dock, terminal tab, SSH host and overview");
      check(get("fleet-load-error").hidden, "successful recovery clears the error");
      check(document.activeElement !== tab("terminals"), "restoring the dock on reload does not focus its tab");
      sessionStorage.removeItem(resume);
      await fetch("/report", {method:"POST", body:"ok"});
      return;
    }

    window.KagentNavigation.openWorkspace(project);
    check(!await window.KagentFleet.connectHost(alias, "remote/kagent_tmux.py"), "configure the SSH fixture");
    await waitFor(() => window.KagentChat.sessionId === 1 && closedFiles(), "a new conversation defaults to a closed Files dock and local host");
    toggle.click();
    await showDirectory(project.path, "本机目录.txt");
    setHost(alias);
    await showDirectory(remoteHome, "远端主目录.txt");
    go(remembered);
    await showDirectory(remembered, "已访问目录.txt");
    go(obsolete);
    await waitFor(() => finishLate, "the first conversation has a directory read in flight");

    composer.focus();
    await window.KagentChat.selectSession(null, 1);
    await waitFor(closedFiles, "creating another conversation does not inherit the open SSH Files dock");
    check(document.activeElement === composer, "a wide conversation switch keeps the composer focused");
    toggle.click();
    await showDirectory(project.path, "本机目录.txt");
    setHost(alias);
    await showDirectory(remoteHome, "远端主目录.txt");
    finishLate();
    await new Promise(resolve => setTimeout(resolve, 0));
    check(path.value === remoteHome && !get("files-list").textContent.includes("延迟响应.txt"),
      "a stale directory response does not cross conversations even on the same SSH host");
    setHost("");
    tab("research").click();
    get("tools-close").click();
    check(pane.hidden && activeTab("research"), "closing the second conversation's Research dock retains its last tab");

    composer.focus();
    const recentCalls = calls.length;
    await window.KagentChat.selectSession(1, 2);
    await waitFor(() => !pane.hidden && activeTab("files") && host.value === alias,
      "returning to the first conversation restores the open Files dock and SSH selection");
    await showDirectory(remembered, "已访问目录.txt");
    check(calls.slice(recentCalls).some(args => args.host === alias && args.path === remembered) && document.activeElement === composer,
      "a restored directory is re-read for its original conversation without stealing focus");
    tab("terminals").click();
    overview.click();
    await waitFor(terminalMemory, "the first conversation is using SSH terminal overview");

    await window.KagentChat.selectSession(2, 1);
    check(pane.hidden && activeTab("research"), "switching to the second conversation restores its closed Research dock");
    toggle.click();
    check(!pane.hidden && activeTab("research"), "reopening the second dock reveals its remembered Research tab");
    get("tools-close").click();
    await window.KagentChat.selectSession(1, 2);
    await waitFor(terminalMemory, "the first conversation restores its shown Terminal overview and exact SSH host");

    window.KagentNavigation.openWorkspace(otherProject);
    await waitFor(closedFiles, "the same conversation in a different project has an independent closed Files default");
    toggle.click();
    tab("research").click();
    window.KagentNavigation.openWorkspace(project);
    await waitFor(terminalMemory, "returning to the first project restores its own expanded Terminal state");
    check(document.activeElement === composer, "restoring a visible dock on project navigation leaves the chat focus alone");
    window.KagentNavigation.openWorkspace(otherProject);
    await waitFor(() => !pane.hidden && activeTab("research") && host.value === "", "the second project retains its own open Research dock");
    window.KagentNavigation.openWorkspace(project);
    await waitFor(terminalMemory, "the first project's Terminal state is ready to reload");
    sessionStorage.setItem(resume, "yes");
    location.reload();
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
