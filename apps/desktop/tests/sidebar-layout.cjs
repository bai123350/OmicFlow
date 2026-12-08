module.exports = async function checkSidebarLayout() {
  const get = id => document.getElementById(id);
  const check = (condition, message) => { if (!condition) throw Error(message); };
  async function until(condition, message) {
    for (let attempt = 0; attempt < 120; attempt++) {
      if (condition()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  }
  try {
    const invoke = window.__TAURI__.core.invoke;
    const originalTitle = "原有会话";
    const searchTitle = "Study Marker – a long session title that must fit on a single row without spilling into the chat pane";
    window.turns.push({user:originalTitle, answer:"原有答复", mode:"local", evidence:[]});
    let last = 1;
    for (let index = 1; index <= 30; index++) {
      last = await invoke("chat_select_session", {id:null, expectedId:last});
      window.turns.push({user:index === 30 ? searchTitle : `会话 ${index}`, answer:"已保存", mode:"local", evidence:[]});
    }
    await invoke("chat_select_session", {id:1, expectedId:last});
    const selectionCount = window.sessionSelections.length;
    window.KagentNavigation.openWorkspace({name:"侧栏测试", path:"C:\\Research\\Sidebar"});
    const sidebar = get("workspace-sidebar");
    const list = get("sidebar-session-list");
    const search = get("sidebar-session-search");
    const create = get("sidebar-new-session");
    check(search && create, "the sidebar exposes inline search and a distinct new session button");
    const allSessions = () => [...list.querySelectorAll("[data-session-id]")];
    const active = () => list.querySelector('[aria-current="true"]');
    const query = (value, input = search) => {
      input.value = value;
      input.dispatchEvent(new Event("input", {bubbles:true}));
    };
    await until(() => allSessions().length === 31 && !create.disabled, "all 31 sessions are available in the sidebar");
    if (innerWidth <= 900) {
      check(!search.getClientRects().length && !create.getClientRects().length,
        "the compact rail keeps the search and create controls in the session dialog");
      const sessionControl = sidebar.querySelector('[data-library="sessions"]');
      sessionControl.click();
      await until(() => get("library-session-search"), "the compact session dialog offers search");
      const dialog = get("workspace-library");
      const modalSearch = get("library-session-search");
      modalSearch.focus();
      query("study marker", modalSearch);
      await until(() => dialog.querySelectorAll("[data-session-id]").length === 1, "the compact dialog searches the whole list");
      const match = dialog.querySelector("[data-session-id]");
      check(match.dataset.sessionId === String(last) && document.activeElement === modalSearch,
        "typing keeps focus while the compact search displays the correct session");
      match.click();
      await until(() => !dialog.open && active()?.dataset.sessionId === String(last), "the compact search result opens the conversation");
      sessionControl.click();
      await until(() => get("library-new-session") && !get("library-new-session").disabled, "the compact dialog offers creation");
      get("library-new-session").click();
      await until(() => !dialog.open && active()?.dataset.sessionId === String(last + 1), "the compact dialog creates a conversation");
      await fetch("/report", {method:"POST", body:"ok"});
      return;
    }
    const {width} = sidebar.getBoundingClientRect();
    check(width >= 189 && width <= 201 && list.scrollHeight > list.clientHeight && getComputedStyle(list).overflowY === "auto",
      "the 190–200 px sidebar gives its session list an independent scroll area");
    const controls = [get("open-task-history"), sidebar.querySelector('[data-library="mcp"]'), sidebar.querySelector('[data-library="skills"]')];
    const top = controls[0].getBoundingClientRect().top;
    check(controls.every(control => Math.abs(control.getBoundingClientRect().top - top) <= 1) &&
      top >= list.getBoundingClientRect().bottom - 1 && get("projects-back").getBoundingClientRect().top >= top,
      "the tools are grouped in one footer row below the scrollable list");
    const draft = get("chat-question");
    draft.value = "未发送的草稿";
    draft.dispatchEvent(new Event("input", {bubbles:true}));
    query("no such session");
    check(!allSessions().length && list.querySelector(".sidebar-session-status"), "unmatched searches have an empty state");
    query("  sTuDy mArKeR  ");
    const match = allSessions()[0];
    check(allSessions().length === 1 && match.dataset.sessionId === String(last) &&
      (match.title === searchTitle || match.querySelector("[title]")?.title === searchTitle),
      "search matches a title beyond the old eight-item limit and retains the full tooltip");
    match.click();
    await until(() => active()?.dataset.sessionId === String(last), "selecting a result opens the matching session");
    query(originalTitle);
    allSessions()[0].click();
    await until(() => active()?.dataset.sessionId === "1" && draft.value === "未发送的草稿", "returning to a session restores its draft");
    create.click();
    create.click();
    await until(() => active()?.dataset.sessionId === String(last + 1), "the sidebar button creates and activates a new conversation");
    check(!search.value && window.sessionSelections.length === selectionCount + 3 && !draft.value,
      "creation clears the filter and rapid activation creates only one conversation");
    const previous = history.state.project;
    window.KagentSettings.open("general");
    const language = get("settings-language");
    language.value = "en";
    language.dispatchEvent(new Event("change"));
    get("workspace-settings").close();
    await until(() => controls[2].textContent.includes("Skills"), "the tool labels use English in the English interface");
    check(search.getAttribute("placeholder")?.includes("Search") && history.state.project.path === previous.path,
      "sidebar search localizes without navigating away from the project");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
