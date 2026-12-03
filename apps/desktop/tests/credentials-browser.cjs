// Serialized by the Chromium regression harness and run against the real settings UI.
module.exports = async function checkServiceCredentials() {
  const get = id => document.getElementById("credentials-" + id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (value, message) => { if (!value) throw Error(message); };
  const builtin = {scope:"openalex", variable:"OPENALEX_API_KEY", name:"OpenAlex", stored:false, from_env:true};
  let items = [builtin], failRead = true, supported = true;
  let writes = 0;
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "list_service_credentials") {
      if (failRead) throw Error("模拟读取错误");
      return {supported, items:structuredClone(items)};
    }
    if (command === "save_service_credential") {
      writes++;
      const {key, ...data} = args;
      check(key === "synthetic-secret-" + writes, "new masked value reached the requested save");
      items = items.filter(item => data.variable !== item.variable);
      items.push({...data, stored:true, from_env:false}); return;
    }
    if (command === "remove_service_credential") {
      items = items.filter(item => item.scope !== args.scope || item.variable !== args.variable);
      if (args.scope === "openalex") items.unshift(builtin);
      return;
    }
    return invoke(command, args);
  };
  const action = (variable, text) => {
    const card = [...get("list").children].find(el => el.dataset.credentialVariable === variable);
    [...card.querySelectorAll("button")].find(button => button.textContent === text).click();
  };
  const save = async () => {
    get("key").value = "synthetic-secret-" + (writes + 1);
    get("form").requestSubmit();
    await tick();
    check(!get("key").value && get("form").hidden && !get("panel").textContent.includes("synthetic-secret"), "saved key disappeared from the editor and listing");
  };
  try {
    window.KagentSettings.open("credentials"); await tick();
    check(!get("retry").hidden && get("status").textContent.includes("模拟读取错误"), "vault failure can be retried");
    failRead = false; get("retry").click(); await tick();
    check(get("list").textContent.includes("来自环境变量"), "OpenAlex shows environment fallback");
    action(builtin.variable, "设置");
    check(get("key").type === "password" && get("key").value === "" && get("variable").readOnly, "fixed provider identity and write-only masked entry");
    await save();
    get("add").click();
    get("name").value = "研究文库";
    get("variable").value = "MY_RESEARCH_TOKEN";
    await save();
    action("MY_RESEARCH_TOKEN", "替换");
    check(get("key").value === "" && get("variable").readOnly && get("name").value === "研究文库", "replace does not prefill a key or rebind its target");
    await save();
    action("MY_RESEARCH_TOKEN", "移除");
    action("MY_RESEARCH_TOKEN", "取消");
    check(items.length === 2, "cancel keeps the original credential");
    action("MY_RESEARCH_TOKEN", "移除");
    action("MY_RESEARCH_TOKEN", "确认移除"); await tick();
    action(builtin.variable, "移除");
    action(builtin.variable, "确认移除"); await tick();
    check(get("list").children.length === 1 && get("list").textContent.includes("来自环境变量"), "remove restores only the configured environment fallback");
    get("add").click(); get("key").value = "unsubmitted-synthetic";
    const closed = new Promise(resolve => get("panel").closest("dialog").addEventListener("close", resolve, {once:true}));
    document.getElementById("settings-back").click(); await closed;
    check(!get("key").value, "closing settings removes an unsubmitted secret");
    supported = false;
    window.KagentSettings.open("credentials"); await tick();
    check(get("add").hidden && !get("list").querySelector("button") && get("status").textContent.includes(builtin.variable), "unsupported vault offers the environment fallback");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
