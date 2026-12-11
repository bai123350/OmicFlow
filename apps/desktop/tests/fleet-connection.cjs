module.exports = async function checkFleetConnection() {
  const get = id => document.getElementById(id);
  const check = (condition, message) => { if (!condition) throw Error(message); };
  const settle = () => new Promise(resolve => setTimeout(resolve, 0));
  const fleet = window.KagentFleet;
  const tools = window.KagentWorkspaceTools;
  const writes = new Map();
  const fileReads = [];
  const original = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "update_fleet_host") {
      await new Promise((resolve, reject) => writes.set(args.host, {resolve, reject}));
    }
    if (command === "watch_resources") return 71;
    if (command === "workspace_list_files") {
      fileReads.push(args);
      return {path:args.path ?? "/", parent:null, entries:[], truncated:false};
    }
    return original(command, args);
  };
  async function submit(host) {
    openTerminalTools();
    if (get("connection").hidden) get("add").click();
    get("host").value = host;
    get("connect-form").requestSubmit();
    await settle();
    check(writes.has(host), "host registration is in flight");
    return writes.get(host);
  }
  try {
    await projectDocument();
    const projectA = {name:"A", path:"C:\\Research\\FleetA"};
    const projectB = {name:"B", path:"C:\\Research\\FleetB"};
    window.KagentNavigation.openWorkspace(projectA);
    const projectWrite = await submit("project-host");
    window.KagentNavigation.openWorkspace(projectB);
    tools.open("files");
    get("chat-question").focus();
    projectWrite.resolve();
    await settle();
    check(fleet.nodes().some(node => node.host === "project-host"), "the host is still registered globally");
    check(tools.state().host === "" && document.activeElement === get("chat-question") &&
      fileReads.some(read => read.host === null && read.projectPath === projectB.path) &&
      !fileReads.some(read => read.host === "project-host"), "registration from project A leaves project B on local files");

    // Both sessions remember the same terminal tab and selected host.
    openTerminalTools();
    await window.KagentChat.selectSession(null, 1);
    openTerminalTools();
    await window.KagentChat.selectSession(1, 2);
    const sessionWrite = await submit("session-host");
    await window.KagentChat.selectSession(2, 1);
    get("chat-question").focus();
    sessionWrite.resolve();
    await settle();
    check(tools.state().host === "" && document.activeElement === get("chat-question") &&
      get("connection").hidden, "a registration in the first session leaves the second session intact");

    const staleFailure = await submit("failed-host");
    get("cancel").click();
    get("add").click();
    get("host").value = "another-host";
    staleFailure.reject("old registration failed");
    await settle();
    check(!get("connection").hidden && !get("form-error").textContent && get("host").value === "another-host",
      "a failed registration leaves the reopened form and its draft intact");
    const current = await submit("another-host");
    get("connect-form").requestSubmit();
    current.resolve();
    await settle();
    check(get("connection").hidden && tools.state().host === "another-host" && document.activeElement === get("tools-host"),
      "saving from the active form selects and focuses its host");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
