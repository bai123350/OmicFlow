module.exports = async function checkProjectContext() {
  const get = id => document.getElementById("context-" + id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const previous = window.__TAURI__.core.invoke;
  const project = {name:"Context A", path:"C:\\fixture\\context-a"};
  const requests = [];
  let current = {text:"old",source:"settings",revision:1,session_id:1,session_revision:1,masked:false};
  window.__TAURI__.core.invoke = async (name,args) => {
    if (!name.includes("project_context")) return previous(name,args);
    requests.push({name,args});
    if (name === "get_project_context") return {...current};
    if (name === "preview_project_context_file") return "Reviewed SI units";
    if (name === "save_project_context") {
      current = {...current, revision:2, source:args.source, text:args.text};
    }
    if (name === "reload_project_context") current.session_revision = current.revision;
    return {...current};
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    window.KagentSettings.open("project-context");
    await tick();
    check(get("draft").value === "old" && get("reload").disabled, "read saved project and active chat");
    get("import").open = true;
    get("file").value = "wisp";
    get("preview").click(); await tick();
    check(!get("preview-panel").hidden && get("draft").value === "old", "file preview preserves existing draft");
    get("adopt").click();
    check(get("draft").value === "Reviewed SI units" && !get("save").disabled, "explicit adoption remains a draft");
    check(!requests.some(r => r.name === "save_project_context"), "file preview or adoption does not persist");
    get("save").click(); await tick();
    const save = requests.find(r => r.name === "save_project_context");
    check(save.args.projectPath === project.path && save.args.source === "wisp" && save.args.revision === 1, "save the reviewed source at its revision");
    check(get("session").textContent.includes("版本 1") && !get("reload").disabled, "existing chat retains its pinned instructions");
    get("reload").click(); await tick();
    check(get("reload").disabled && get("session").textContent.includes("版本 2"), "explicit reload updates active chat only");
    get("clear").click();
    check(get("draft").value === "" && !get("save").disabled, "clear is an editable draft");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST",body:String(error?.stack || error)});
  } finally {
    window.__TAURI__.core.invoke = previous;
  }
};
