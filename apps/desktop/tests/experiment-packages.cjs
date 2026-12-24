module.exports = async function experimentPackages() {
  const find = selector => document.querySelector(selector);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  async function waitFor(predicate, message) {
    for (let i = 0; i < 150; i++) {
      if (predicate()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  }
  const project = {name:"环境复现",path:"C:\\Research\\Versions"};
  const recipe = {name:"heat",host:"node-a",root:"/srv/heat",script:"src/model.py",
    inputs:{data:"data.csv"},parameters:{},max_seconds:60,script_sha256:"1".repeat(64)};
  const run_id = crypto.randomUUID();
  const run = {project:project.path,session_id:1,run_id,recipe,input:"data",timeout_seconds:10,params:{},
    receipt:{run_id,status:"succeeded",metrics:{},script_sha256:recipe.script_sha256,artifacts:[]}};
  const original = window.__TAURI__.core.invoke;
  const calls = [];
  const profile = {manifest:{language:"python",system:"Linux",machine:"x86_64",version:"3.11",packages:{numpy:"1.26"}},sha256:"2".repeat(64)};
  const saved = {id:5,saved:1730000000,profile,events:[]};
  const destination = "/srv/heat/.omicflow-runs/.environments/"+crypto.randomUUID();
  window.__TAURI__.core.invoke = async (cmd,args) => {
    if (cmd === "watch_resources" && args.host === recipe.host) return 42;
    if (cmd === "experiment_recipes") return [recipe];
    if (cmd === "registered_experiment_runs") return [run];
    if (cmd !== "experiment_packages") return original(cmd,args);
    const request = args.request;
    calls.push(request);
    if (request.action === "load" && !request.request_id) return null;
    if (request.action === "compare") saved.events.unshift({action:"compare",changes:[{name:"numpy",before:"1.26",after:"2.0"}],saved:1730000001});
    if (request.action === "rebuild") saved.events.unshift({action:"rebuild",changes:[],directory:destination,saved:1730000002});
    return saved;
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await window.KagentFleet.connectHost(recipe.host, "/opt/probe.py");
    await waitFor(() => window.KagentChat.sessionId === 1 && !find("#chat-model-toggle").disabled,"project session");
    find("#open-registered-experiments").click();
    const before = selector => find("#experiment-preview "+selector);
    await waitFor(() => before(".package-panel"),"version panel available before launch");
    check(!calls.length,"no automatic probe");
    before(".package-panel summary").click();
    await waitFor(() => before(".package-capture"),"open a scoped panel");
    before(".package-capture").click();
    await waitFor(() => before(".package-panel").textContent.includes("1.26"),"show package versions");
    before(".package-compare").click();
    await waitFor(() => before(".package-panel").textContent.includes("2.0"),"show package drift");
    check(before(".package-rebuild").disabled,"must explicitly opt in to offline rebuild");
    before("input[type=checkbox]").click();
    before(".package-rebuild").click();
    await waitFor(() => before(".package-panel").textContent.includes(destination),"show new isolated path");
    const last = calls.at(-1);
    check(last.action === "rebuild" && last.approved && last.profile_id === 5 &&
      last.expected_recipe.script_sha256 === recipe.script_sha256,"rebuild exactly the reviewed snapshot");
    find("#experiment-runs .package-panel summary").click();
    await waitFor(() => find("#experiment-runs .package-panel").textContent.includes("1.26"),"review bound history");
    check(calls.at(-1).request_id === run_id && !find("#experiment-runs .package-capture"),
      "historical scope follows the run and cannot be backfilled");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report",{method:"POST",body:String(error.stack || error)});
  }
};
