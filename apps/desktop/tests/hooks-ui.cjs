module.exports = async function checkHooks() {
  const get = id => document.getElementById("hook-" + id);
  const tick = () => new Promise(resolve => setTimeout(resolve,0));
  const check = (ok,msg) => { if (!ok) throw Error(msg); };
  const orig = window.__TAURI__.core.invoke;
  const project = {path:"C:\\test\\hooks", name:"Hooks"};
  const configs = [];
  let data = {revision:0,config:{summary:false,min_failures:2,failure_percent:50,hooks:[]},trusted_digest:null,recent:[]};
  window.__TAURI__.core.invoke = async (name,args) => {
    if (name === "get_hook_settings") return structuredClone(data);
    if (name === "save_hook_settings") {
      configs.push(args.config);
      data = {...data,revision:data.revision+1,config:structuredClone(args.config)};
      return structuredClone(data);
    }
    if (name === "preview_project_hooks") return {digest:"fixture-sha256",hooks:[{name:"Check",event:"Stop",args:["literal argument"]}]};
    if (name === "trust_project_hooks") {
      check(args.projectPath===project.path && args.previous===data.trusted_digest,"trust applies only to the reviewed project and revision");
      data.trusted_digest=args.digest;return structuredClone(data);
    }
    return orig(name,args);
  };
  try {
    await projectDocument();window.KagentNavigation.openWorkspace(project);
    window.KagentSettings.open("hooks");await tick();
    check(!get("summary").checked && get("min").disabled,"failure summary is opt-in");
    get("summary").click();get("min").value="3";get("rate").value="60";get("save-summary").click();await tick();
    check(configs[0].summary && configs[0].min_failures===3 && configs[0].failure_percent===60,"set both failure thresholds");
    get("new").click();get("name").value="Check";get("exe").value="C:\\Tools\\validator.exe";get("args").value="--check\na literal argument";
    get("enabled").click();get("save-command").click();await tick();
    check(data.config.hooks[0].args[1]==="a literal argument" && data.config.hooks[0].enabled,"literal argument boundaries survive a save");
    get("list").querySelectorAll("button")[1].click();await tick();
    check(!data.config.hooks[0].enabled,"disable a command without deleting its configuration");
    get("preview").click();await tick();
    check(!get("preview-box").hidden && get("preview-text").textContent.includes("literal argument") && !data.trusted_digest,"preview full command before trust");
    get("trust").click();await tick();
    check(data.trusted_digest==="fixture-sha256"&&!get("revoke").disabled,"trust the exact digest");
    get("revoke").click();await tick();
    get("list").querySelectorAll("button")[2].click();await tick();
    check(!data.trusted_digest && !data.config.hooks.length,"revoke the project file and remove app command");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error) {await fetch("/report",{method:"POST",body:String(error.stack || error)});}
  finally {window.__TAURI__.core.invoke=orig;}
};
