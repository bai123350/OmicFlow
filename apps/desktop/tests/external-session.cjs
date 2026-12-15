module.exports = async function externalSession() {
  const get = id => document.getElementById(id);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  async function until(condition, message) {
    for (let attempt = 0; attempt < 150; attempt++) {
      if (condition()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  }
  const invoke = window.__TAURI__.core.invoke;
  const input = get("chat-question");
  const log = get("chat-log");
  const clear = get("chat-clear");
  const confirm = get("chat-do-clear");
  const reload = get("chat-reload");
  const clearIds = [];
  const journalSelections = [];
  let rejectHistory, finishModel, finishSave, holdHistory = false, holdModel = false;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "chat_clear") {
      clearIds.push(args.sessionId);
      journalSelections.push(args.clearJournal);
    }
    if (command === "chat_history" && holdHistory) {
      holdHistory = false;
      return new Promise((_, reject) => { rejectHistory = reject; });
    }
    const result = await invoke(command, args);
    if (command === "chat_add_model") {
      return new Promise(resolve => { finishSave = () => resolve(result); });
    }
    if (command === "chat_model_catalog" && holdModel) {
      holdModel = false;
      return new Promise(resolve => {
        finishModel = () => resolve({...result, selected:{provider:"anthropic",model:"claude-sonnet-fixture"}});
      });
    }
    return result;
  };
  const openList = () => document.querySelector('[data-library="sessions"]').click();
  function type(text) {
    input.value = text;
    input.dispatchEvent(new Event("input", {bubbles:true}));
  }
  try {
    await projectDocument();
    window.turns.push({user:"会话甲",answer:"甲的记录",mode:"local",evidence:[]});
    window.KagentNavigation.openWorkspace({name:"会话切换",path:"C:\\Research\\Sessions"});
    await until(() => window.KagentChat.sessionId === 1 && !clear.disabled && log.textContent.includes("甲的记录"), "open A");
    type("甲的草稿");
    clear.click();
    check(!get("chat-confirm").hidden, "A has a pending confirmation");
    check(get("clear-journal") && !get("clear-journal").checked,"clearing chat keeps the journal by default");
    get("clear-journal").click();

    // A second instance switches the shared store without calling the first window's selectSession.
    await invoke("chat_select_session", {id:null,expectedId:1});
    window.turns.push({user:"会话乙",answer:"乙的记录",mode:"local",evidence:[]});
    holdHistory = true;
    openList();
    await until(() => window.KagentChat.sessionId === 2, "see B in the refreshed list");
    get("library-close").click();
    confirm.click();
    check(!clearIds.length && get("chat-confirm").hidden, "A's confirmation must never clear B");
    check(!input.value && !log.textContent.includes("甲的记录") && clear.disabled, "B cannot act on A's draft or history");
    await until(() => rejectHistory, "read B's history");
    rejectHistory("临时读取失败");
    await until(() => !reload.hidden && !reload.disabled, "allow a failed session load to retry");
    type("乙的草稿");
    clear.click();
    confirm.click();
    get("chat-form").requestSubmit();
    check(!clearIds.length && !window.chatRequests.length, "failed switch blocks both clear and send");

    holdModel = true;
    reload.click();
    await until(() => finishModel && log.textContent.includes("乙的记录"), "retry B's history and model");
    check(clear.disabled && get("chat-send").disabled, "wait for B's model binding");
    finishModel();
    await until(() => !clear.disabled && !get("chat-send").disabled, "B is fully loaded");
    check(/claude/i.test(get("chat-model-toggle").textContent), "the new selection belongs to B");
    clear.click();
    confirm.click();
    await until(() => clearIds.length === 1 && !clear.disabled, "allow a new confirmation for B");
    check(clearIds[0] === 2, "only clear the displayed B");
    check(journalSelections[0] === false,"the journal opt-in never follows a session switch");

    // B's model save finishes after the sidebar has already discovered A.
    const saving = window.KagentModels.configure({provider:"deepseek",model:"deepseek-chat"});
    await until(() => finishSave, "save B's model");
    await invoke("chat_select_session", {id:1,expectedId:2});
    let listed;
    document.addEventListener("kagent:sessions-listed", event => { listed = event.detail.active; });
    openList();
    await until(() => listed === 1, "see A while saving B's model");
    get("library-close").click();
    check(window.KagentChat.sessionId === 2 && clear.disabled, "wait for the pending save before switching");
    holdModel = true;
    finishModel = undefined;
    finishSave();
    await saving;
    await until(() => finishModel && log.textContent.includes("甲的记录"), "reload A after saving B");
    finishModel();
    await until(() => window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled, "restore A");
    check(!clear.disabled && !get("chat-send").disabled, "the completed save must not invalidate A's model load");
    check(input.value === "甲的草稿", "the external switch kept A's own draft");
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST",body:String(error.stack || error)});
  }
};
