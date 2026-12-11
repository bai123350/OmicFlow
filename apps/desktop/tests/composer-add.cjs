module.exports = async function checkComposerAdd() {
  const get = id => document.getElementById(id);
  const check = (result, message) => { if (!result) throw Error(message); };
  const waitFor = async (condition, message) => {
    for (let attempt = 0; attempt < 120; attempt++) {
      const result = condition();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  };
  const project = {name:"示例项目",path:"C:\\Research\\Composer Menu"};
  const filename = "diagram-notes.txt";
  const file = `${project.path}\\${filename}`;
  const nativeCalls = [];
  const listed = [];
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (name, args) => {
    if (name === "workspace_list_files") {
      listed.push(args);
      return {path:project.path,parent:"C:\\Research",truncated:false,entries:[{
        name:filename,path:file,kind:"file",size:21,modified:null,
      }]};
    }
    if (name === "select_project_folder" || name === "select_composer_files") nativeCalls.push(name);
    if (name === "list_workflow_templates" || name === "list_specialists" || name === "list_acp_agents") return [];
    if (name === "list_task_runs") return {items:[],page:1,pages:1,total:0};
    return invoke(name, args);
  };

  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await waitFor(() => window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled,
      "the project's composer has an active conversation");
    const input = get("chat-question");
    const toggle = get("chat-templates-toggle");
    const popup = get("chat-templates");
    const root = get("chat-add-actions");
    const button = id => get(`chat-add-${id}`);
    const examples = button("examples");
    const assistants = button("assistants");
    const original = "请替换后核对";
    const type = text => {
      input.value = text;
      input.dispatchEvent(new Event("input", {bubbles:true}));
    };
    const press = key => document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {key,bubbles:true,cancelable:true}));
    const visible = node => Boolean(node?.getClientRects().length);
    const onScreen = node => {
      const {left,right,top,bottom,width,height} = node.getBoundingClientRect();
      return width > 0 && height > 0 && left >= -1 && right <= innerWidth + 1 && top >= -1 && bottom <= innerHeight + 1;
    };
    function open() {
      toggle.focus();
      toggle.click();
      check(visible(root) && toggle.getAttribute("aria-expanded") === "true", "plus opens the top-level additions menu");
    }
    function closeSettings() {
      get("workspace-settings").close();
    }
    async function chooseAssistant(id, section) {
      open();
      button("assistants-toggle").click();
      get(id).click();
      await waitFor(() => get("workspace-settings").open &&
        visible(document.querySelector(`[data-settings-section="${section}"]`)), `open the existing ${section} chooser from Add`);
      check(!visible(popup) && input.value === original && !window.chatRequests.length,
        `opening ${section} preserves the unsent draft`);
      closeSettings();
    }

    check(toggle.textContent.includes("添加") && root && examples && assistants && !visible(popup),
      "the composer replaces the direct task-examples button with a collapsed Add menu");
    type(original);
    input.focus();
    input.setSelectionRange(1, 3);
    open();
    check(visible(button("project-file")) && visible(button("project-directory")) && visible(button("task-history")) &&
      !visible(examples) && !visible(assistants) && root.contains(document.activeElement) && onScreen(popup),
      "root menu offers project references, assistants, examples and task history fully within the window");
    const first = document.activeElement;
    press("ArrowDown");
    check(root.contains(document.activeElement) && document.activeElement !== first, "Arrow Down moves among addition actions");
    press("ArrowUp");
    check(document.activeElement === first, "Arrow Up returns to the previous addition action");

    const exampleOpener = button("examples-toggle");
    exampleOpener.click();
    check(!visible(root) && visible(examples) && examples.contains(document.activeElement) && onScreen(popup),
      "task samples open an in-place keyboard-accessible submenu within the viewport");
    press("Escape");
    check(visible(root) && !visible(examples) && document.activeElement === exampleOpener,
      "Escape from a submenu restores its launcher while leaving Add open");
    press("Escape");
    check(!visible(popup) && document.activeElement === toggle && toggle.getAttribute("aria-expanded") === "false",
      "Escape from the root closes Add and restores the plus button");

    open();
    exampleOpener.click();
    const drafts = [...examples.querySelectorAll("button[data-draft]")];
    const report = drafts.find(anchor => anchor.dataset.draft === "导出研究报告");
    check(drafts.length >= 6 && examples.querySelector("[data-iterate]") && report &&
      drafts.some(anchor => anchor.dataset.draft.startsWith("科研计划：")), "the submenu preserves the existing samples and report example");
    const example = drafts.find(anchor => anchor.dataset.draft.startsWith("检索文献："));
    example.scrollIntoView({block:"nearest"});
    const box = example.getBoundingClientRect();
    check(example.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2)),
      "a sample can be scrolled into reach and clicked at this window size");
    example.click();
    check(input.value === `请${example.dataset.draft}后核对` && document.activeElement === input &&
      !visible(popup) && !window.chatRequests.length, "a task sample replaces only the original selection and leaves an editable draft");

    type(original);
    await chooseAssistant("choose-workflow", "workflows");
    await chooseAssistant("choose-acp", "acp");
    await chooseAssistant("choose-specialist", "specialists");
    open();
    button("task-history").click();
    check(get("task-history").open && !visible(popup) && input.value === original && !window.chatRequests.length,
      "the task history addition opens the existing history instead of sending a command as chat");
    get("task-history-close").click();

    open();
    button("project-file").click();
    await waitFor(() => !get("files-pane").hidden && get("files-path").value === project.path &&
      get("files-list").textContent.includes(filename), "the Files picker opens inside the current project's local directory");
    check(listed.some(({host,path}) => host === null && path === project.path) && !nativeCalls.length &&
      input.value === original && !visible(popup), "browsing existing project files reuses Files without a native upload or a draft edit");
    get("tools-close").click();
    check(input.value === original && visible(input), "closing Files returns to the same unchanged draft");

    input.focus();
    input.setSelectionRange(1, 3);
    open();
    button("project-directory").click();
    check(input.value === `请${project.path}后核对` && document.activeElement === input &&
      !visible(popup) && !window.chatRequests.length && !nativeCalls.length,
      "adding the current project directory inserts its exact path into the editable draft without sending or opening a native chooser");

    type("前文\n替换主题\n后文");
    input.setSelectionRange(3, 7);
    open();
    exampleOpener.click();
    const pair = [...examples.querySelectorAll("button")].find(item => item.textContent.includes("PubMed + Crossref"));
    check(pair && example.textContent.includes("Crossref 单库检索") && examples.querySelector("[data-iterate]").textContent.includes("Crossref"),
      "the examples distinguish both Crossref-only commands from the PubMed and Crossref search");
    pair.scrollIntoView({block:"nearest"});
    const pairBox = pair.getBoundingClientRect();
    check(pair.contains(document.elementFromPoint(pairBox.left + pairBox.width / 2, pairBox.top + pairBox.height / 2)),
      "the dual-database example can be clicked in the visible part of the submenu");
    pair.click();
    const picker = get("chat-model-picker");
    const draft = input.value;
    check(draft.startsWith("前文\n请用 PubMed 和 Crossref 检索") && draft.endsWith("\n后文") && !draft.includes("替换主题") &&
      !visible(popup) && visible(picker) && !window.chatRequests.length,
      "local mode inserts the natural-language request at the selected range, then offers a model");
    const model = await waitFor(() => picker.querySelector('[data-provider="deepseek"][data-model="deepseek-chat"]'),
      "the existing model picker lists the fixture model");
    model.click();
    (await waitFor(() => window.modelWrites.shift(), "choosing a model saves the selection")).save();
    await waitFor(() => !visible(picker), "the model picker closes after selection");
    check(input.value === draft && document.activeElement === input && !window.chatRequests.length,
      "selecting a model returns to the editable draft without submitting it");

    type("");
    window.KagentLocale.setLanguage("en");
    open();
    exampleOpener.click();
    check(pair.textContent.includes("Search PubMed") && example.textContent.includes("Search Crossref"), "database examples have English labels");
    pair.click();
    check(input.value.startsWith("Search PubMed and Crossref for ") && !visible(picker) && document.activeElement === input &&
      !window.chatRequests.length, "the English example inserts a real search question directly when a model is selected");
    input.setSelectionRange(input.value.indexOf(" for ") + 5, input.value.length);
    input.setRangeText("studies of open data sharing.", input.selectionStart, input.selectionEnd, "end");
    input.dispatchEvent(new Event("input", {bubbles:true}));
    get("chat-send").click();
    const request = await waitFor(() => window.chatRequests.shift(), "send the edited search through the conversation");
    check(request.question === "Search PubMed and Crossref for studies of open data sharing." &&
      request.modelSelection.model === "deepseek-chat" && request.projectPath === project.path && request.sessionId === 1,
      "the edited topic reaches normal chat with both databases, its model and the current project and session");
    request.complete({user:request.question, request_id:request.requestId, mode:"model", action:"research", answer:"Done."});
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST",body:String(error.stack || error)});
  }
};
