module.exports = async function checkProjectPermissions() {
  const get = id => document.getElementById("perm-" + id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const project = {name:"Permission A",path:"C:\\fixture\\permission-a"};
  const previous = window.__TAURI__.core.invoke;
  const initial = {model:true,acp:true,powershell:true,hooks:true};
  const inherit = {model:null,acp:null,powershell:null,hooks:null};
  const records = new Map(), writes = [];
  const merge = (base, override) => Object.fromEntries(Object.keys(base).map(key=>[key, override[key] ?? base[key]]));
  window.__TAURI__.core.invoke = async (name,args) => {
    if (!["get_project_permissions","save_project_permissions"].includes(name)) return previous(name,args);
    const key = args.projectPath ?? "";
    if (name === "save_project_permissions") {
      writes.push(args);
      records.set(key, {rules:{...args.rules}, revision:args.revision+1});
    }
    const data = records.get(key) || {rules:inherit,revision:0};
    const defaults = key ? merge(initial, (records.get("") || {rules:inherit}).rules) : initial;
    return {defaults,effective:merge(defaults,data.rules),...data};
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    window.KagentSettings.open("permissions");
    await tick();
    check(get("effective-model").textContent.includes("允许"), "factory permission is visible");
    get("deny").click(); get("save").click(); await tick();
    check(writes[0].projectPath === null && !writes[0].rules.model && !writes[0].rules.acp, "bulk deny persists application scope");
    get("scope").value = "project";
    get("scope").dispatchEvent(new Event("change")); await tick();
    check(get("acp").value === "inherit" && get("effective-acp").textContent.includes("阻止"), "project inherits current application values");
    get("acp").value = "allow"; get("acp").dispatchEvent(new Event("change"));
    get("save").click(); await tick();
    check(writes[1].projectPath === project.path && writes[1].rules.acp && writes[1].rules.model === null, "grant only one action in this project");
    get("inherit").click(); get("save").click(); await tick();
    check(get("effective-acp").textContent.includes("阻止") && get("acp").value === "inherit", "reset resumes inherited policy");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST",body:String(error?.stack || error)});
  } finally {
    window.__TAURI__.core.invoke = previous;
  }
};
