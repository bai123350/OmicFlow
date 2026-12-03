module.exports = async function projectDirectoryDefaults() {
  const original = window.__TAURI__.core.invoke;
  const root = "C:/study/projects";
  const override = "C:/other";
  let saved = {path:null, available:false}, hold = false, pending, requested, picked, creations = [];
  window.__TAURI__.core.invoke = async (name, args) => {
    if (name === "get_project_directory_default") {
      if (hold) return new Promise(resolve => {pending = resolve;});
      return {...saved};
    }
    if (name === "save_project_directory_default") {
      if (args.path === "invalid") throw Error("请选择本机绝对目录");
      saved = {path:args.path, available:Boolean(args.path)};
      return {...saved};
    }
    if (name === "select_project_folder") {
      requested = args?.initialDirectory;
      return picked;
    }
    if (name === "project_create") {
      creations.push(args);
      throw Error("fixture complete");
    }
    return original(name, args);
  };
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  try {
    const home = await projectDocument();
    const el = id => home.getElementById(id);
    const field = el("project-path");
    window.KagentSettings.open("general"); await tick();
    const panel = document.getElementById("project-directory-default-controls");
    const input = panel.querySelector("#project-default-path");
    const save = () => panel.querySelector("form").requestSubmit();
    const status = panel.querySelector("#project-default-status");
    picked = root;
    panel.querySelector("#project-default-browse").click(); await tick();
    check(input.value === root && saved.path === null, "selecting a parent does not create or save a project");
    save(); await tick();
    check(saved.path === root, "persist selected root");
    input.value = "invalid"; save(); await tick();
    check(saved.path === root && status.textContent.includes("绝对"), "invalid location leaves working default intact");
    panel.querySelector("#project-default-retry").click(); await tick();
    document.getElementById("settings-back").click(); await tick();
    el("project-new").click(); await tick();
    check(field.value === root, "create form receives stored parent");
    picked = null; requested = undefined;
    el("project-browse").click(); await tick();
    check(requested === root && field.value === root, "native picker starts in the default parent and cancellation preserves it");
    picked = override;
    el("project-browse").click(); await tick();
    el("project-name").value = "study";
    el("project-form").requestSubmit(); await tick();
    check(creations.length === 1 && creations[0].parent === override && saved.path === root, "explicit override reaches create without changing default");
    el("project-cancel").click(); await tick();
    hold = true;
    el("project-new").click(); await tick();
    field.value = override; field.dispatchEvent(new Event("input"));
    pending({...saved}); await tick();
    check(field.value === override, "late preference never overwrites a typed override");
    el("project-cancel").click(); await tick();
    el("project-new").click(); await tick();
    const oldRead = pending;
    el("project-cancel").click(); await tick();
    el("project-manual").click();
    oldRead({...saved}); await tick();
    check(!field.value, "a closed create form never overwrites an open form");
    requested = root; picked = null;
    el("project-browse").click(); await tick();
    check(!requested, "open-existing picker uses its own normal location");
    el("project-cancel").click(); await tick();
    hold = false; saved.available = false;
    el("project-new").click(); await tick();
    check(!field.value, "stale directory does not prefill creation");
    el("project-cancel").click(); await tick();
    window.KagentSettings.open("general"); await tick();
    check(input.value === root && status.textContent.includes("不可用"), "stale preference is repairable");
    panel.querySelector("#project-default-clear").click(); await tick();
    check(!saved.path && !input.value, "clear preference");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
