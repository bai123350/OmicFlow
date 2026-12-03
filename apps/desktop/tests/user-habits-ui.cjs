module.exports = async function checkUserHabits() {
  const get = id => document.getElementById("habits-" + id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (ok, reason) => { if (!ok) throw Error(reason); };
  const previous = window.__TAURI__.core.invoke;
  let state = {revision: 0, enabled: true, entries: []};
  const edits = [];
  window.__TAURI__.core.invoke = async (name, args) => {
    if (name === "get_user_habits") return structuredClone(state);
    if (name !== "edit_user_habits") return previous(name, args);
    if (args.revision !== state.revision) throw "全局习惯已更新，请重新读取后再保存。";
    const c = args.change;
    edits.push(c);
    if (c.action === "add") state.entries.push({id:"test-entry", text:c.text, masked:false});
    if (c.action === "replace") state.entries.find(entry => entry.id === c.id).text = c.text;
    if (c.action === "enable") state.enabled = c.enabled;
    if (c.action === "delete") state.entries = state.entries.filter(entry => entry.id !== c.id);
    state.revision++;
    return structuredClone(state);
  };
  const draft = text => {
    get("draft").value = text;
    get("draft").dispatchEvent(new Event("input", {bubbles:true}));
  };
  const action = label => [...get("list").querySelectorAll("button")].find(el => el.textContent === label).click();
  try {
    await projectDocument();
    window.KagentSettings.open("memory"); await tick();
    check(get("enabled").checked && !get("add").disabled && get("editor").hidden, "load global preferences without choosing host or directory");
    get("add").click(); draft("Use SI units");
    check(!edits.length, "a draft creates no memory");
    get("save").click(); await tick();
    check(get("list").textContent.includes("Use SI units") && edits[0].action === "add", "explicit save");
    action("编辑"); draft("Report confidence intervals");
    state.revision++; get("save").click(); await tick();
    check(get("feedback").dataset.error === "true" && get("draft").value === "Report confidence intervals", "stale revision preserves local draft");
    get("refresh").click(); await tick(); get("save").click(); await tick();
    check(edits.at(-1).id === "test-entry" && get("editor").hidden, "replace selected habit");
    get("enabled").click(); await tick();
    check(!state.enabled && state.entries.length === 1, "disable without removing saved habits");
    action("删除"); action("取消");
    check(state.entries.length === 1, "cancel removal");
    action("删除"); action("确认删除"); await tick();
    check(get("list").textContent.includes("尚未保存") && !state.entries.length, "delete explicit selection");
    check(document.getElementById("memory-form")?.isConnected, "existing project memory controls coexist");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error?.stack || error)});
  } finally {
    window.__TAURI__.core.invoke = previous;
  }
};
