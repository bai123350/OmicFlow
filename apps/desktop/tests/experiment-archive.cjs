module.exports = async function experimentArchive() {
  const find = selector => document.querySelector(selector);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  async function waitFor(predicate, message) {
    for (let i = 0; i < 150; i++) {
      if (predicate()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  }
  const project = {name:"产物核验",path:"C:\\Research\\Artifacts"};
  const recipe = {name:"heat",host:"node-a",root:"/srv/heat",script:"src/model.py",
    inputs:{data:"data.csv"},parameters:{},max_seconds:60,script_sha256:"1".repeat(64)};
  const run_id = crypto.randomUUID(), file = {name:"tables/result.csv",sha256:"2".repeat(64)};
  const run = {project:project.path,session_id:1,run_id,recipe,input:"data",timeout_seconds:10,params:{},
    receipt:{run_id,run_dir:recipe.root+"/.omicflow-runs/"+run_id,status:"succeeded",
      metrics:{},script_sha256:recipe.script_sha256,artifacts:[file]}};
  const original = window.__TAURI__.core.invoke;
  const calls = [];
  const source = "print('<b>ok</b>')", content = "<em>output</em>";
  window.__TAURI__.core.invoke = async (cmd, args) => {
    if (cmd === "watch_resources" && args.host === recipe.host) return 42;
    if (cmd === "experiment_recipes") return [];
    if (cmd === "registered_experiment_runs") return [run];
    if (cmd !== "experiment_artifact") return original(cmd,args);
    calls.push(args);
    if (args.action === "verify") throw Error("SHA-256 mismatch");
    return {...file,run_id,preview:{kind:"text",content},bytes:20,
      script:source,script_sha256:recipe.script_sha256,archived:true};
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await window.KagentFleet.connectHost(recipe.host, "/opt/probe.py");
    await waitFor(() => window.KagentChat.sessionId === 1 && !find("#chat-model-toggle").disabled,"project session");
    find("#open-registered-experiments").click();
    await waitFor(() => find(".artifact-verify"), "artifact verification available");
    check(!calls.length,"opening history must not fetch remote content");
    find(".artifact-verify").click();
    await waitFor(() => find(".artifact-preview").textContent.includes("SHA-256 mismatch"), "explain mismatched file");
    find(".artifact-freeze").click();
    await waitFor(() => find(".artifact-preview").textContent.includes(source), "archive includes exact script");
    const panel = find(".artifact-preview");
    check(panel.textContent.includes(content) && !panel.querySelector("em,b"),"use text for markup");
    find(".artifact-offline").click();
    await waitFor(() => calls.length === 3 && panel.textContent.includes(source),"read archived copy");
    check(calls.map(c => c.action).join() === "verify,freeze,offline" &&
      calls.every(c => c.projectPath === project.path && c.sessionId === 1 &&
        c.requestId === run_id && c.name === file.name && !c.path && !c.host),"request only the scoped artifact");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report",{method:"POST",body:String(error.stack || error)});
  }
};
