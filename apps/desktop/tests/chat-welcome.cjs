module.exports = async function checkResearchWelcome() {
  const get = id => document.getElementById(id);
  const check = (condition, message) => { if (!condition) throw Error(message); };
  const until = async (condition, message) => {
    for (let tries = 0; tries < 100; tries++) {
      const result = condition();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 25));
    }
    throw Error(message);
  };
  const project = {name:"城市气候研究", path:"C:\\Research\\UrbanClimate"};
  const file = {kind:"file", name:"field-notes.md", path:project.path + "\\field-notes.md", size:12};
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = (command, args) => {
    if (command === "workspace_list_files" && args.path === project.path)
      return Promise.resolve({path:project.path, parent:null, entries:[file], truncated:false});
    if (command === "workspace_preview_file" && args.path === file.path)
      return Promise.resolve({kind:"text", content:"Site observations", truncated:false});
    return invoke(command, args);
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await until(() => window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled, "open the project");
    const empty = get("chat-empty");
    const input = get("chat-question");
    const question = get("chat-welcome-question");
    const materials = get("chat-welcome-materials");
    check(!empty.hidden && question && materials, "the new chat offers framing a question and reading project materials");
    const choose = button => {
      const rect = button.getBoundingClientRect();
      check(rect.width > 0 && rect.height > 0 && rect.left >= 0 && rect.right <= innerWidth &&
        button.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2)),
        "the welcome action can be reached at this window size: " + button.textContent.trim());
      button.focus();
      button.click();
    };
    choose(question);
    check(document.activeElement === input && input.value.slice(input.selectionStart, input.selectionEnd) === "研究主题" &&
      !window.chatRequests.length, "a Chinese starter selects just the topic for editing");
    input.value = "  Keep all my field notes.  ";
    input.dispatchEvent(new Event("input", {bubbles:true}));
    input.setSelectionRange(7, 13);
    const original = input.value;
    choose(question);
    check(input.value === original && input.selectionStart === 7 && input.selectionEnd === 13 &&
      document.activeElement === input, "returning to an existing draft preserves its selection, text and spaces");
    choose(materials);
    const row = await until(() => [...get("files-list").querySelectorAll("button")].find(node => node.textContent.includes(file.name)),
      "open the active project's file picker");
    row.click();
    await until(() => get("files-preview-content").textContent.includes("Site observations"), "read the chosen file");
    get("files-insert").click();
    await until(() => get("chat-file-references").querySelector(".chat-file-reference")?.dataset.filePath === file.path,
      "attach the file to the current draft");
    check(input.value === original && !window.chatRequests.length && document.activeElement === input,
      "reading or attaching the file preserves the draft and sends nothing");
    if (!get("workspace-tools").hidden) get("tools-close").click();
    window.turns.push({user:"Existing question", answer:"Saved answer", mode:"local", evidence:[]});
    get("chat-reload").click();
    await until(() => empty.hidden && get("chat-log").querySelector(".chat-turn"), "history replaces the empty view");
    await window.KagentChat.selectSession(null, 1);
    const next = window.KagentChat.sessionId;
    check(!empty.hidden && !input.value, "a new session gets its own editable empty view");
    window.KagentLocale.setLanguage("en");
    check(question.textContent.includes("Frame a question") && materials.textContent.includes("Read project files"),
      "both entries switch to English");
    choose(question);
    check(input.value.slice(input.selectionStart, input.selectionEnd) === "research topic" && !window.chatRequests.length,
      "the English starter also selects an editable topic without sending");
    await window.KagentChat.selectSession(1, next);
    check(empty.hidden && input.value === original && get("chat-file-references").textContent.includes(file.name),
      "returning to the populated conversation restores its draft and selected file");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
