module.exports = async function checkResearchContext() {
  const get = id => document.getElementById(id);
  const field = name => get(`research-context-${name}`);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (result, message) => { if (!result) throw Error(message); };
  const waitFor = async (condition, message) => {
    for (let attempt = 0; attempt < 120; attempt++) {
      const result = condition();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  };
  const project = {name:"上下文示例", path:"C:\\Research\\Context"};
  const fileName = "研究备注.txt";
  const filePath = `${project.path}\\${fileName}`;
  const workflow = {kind:"workflow", id:"context-workflow", title:"审读工作流"};
  const specialist = {kind:"specialist", id:"context-specialist", title:"方法核验专家"};
  const rawInstructions = "PRIVATE_INSTRUCTION_FIXTURE";
  const rawFile = "PRIVATE_FILE_FIXTURE";
  const draftNote = "未发送的研究草稿";
  const reads = [];
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (name, args) => {
    if (name === "workspace_research_overview") return {tasks:[],artifacts:[],truncated:false};
    if (name === "get_project_context") {
      return new Promise((resolve, reject) => reads.push({args, resolve, reject}));
    }
    if (name === "workspace_list_files") {
      if (args.host !== null || args.path !== project.path) throw Error("Unexpected Files location " + JSON.stringify(args));
      return {path:project.path,parent:null,truncated:false,entries:[{name:fileName,path:filePath,kind:"file",size:21,modified:null}]};
    }
    if (name === "workspace_preview_file") {
      if (args.host !== null || args.path !== filePath) throw Error("Unexpected file reference " + JSON.stringify(args));
      return {kind:"text",content:rawFile,truncated:false};
    }
    return invoke(name, args);
  };

  const readFor = (sessionId, except) => waitFor(() => reads.find(item => item !== except &&
    item.args.sessionId === sessionId && item.args.projectPath === project.path), `read project instruction metadata for session ${sessionId}`);
  const revision = (session_id, session_revision, value, source) =>
    ({session_id, session_revision, revision:value, source, text:rawInstructions, masked:false});
  const type = value => {
    get("chat-question").value = value;
    get("chat-question").dispatchEvent(new Event("input", {bubbles:true}));
  };
  const research = () => {
    if (get("workspace-tools").hidden) get("app-tools-toggle").click();
    if (get("research-pane").hidden) get("tools-tab-research").click();
    return get("research-context");
  };
  const includes = (name, value) => field(name)?.textContent.includes(value);
  const openContext = () => {
    const details = research();
    if (!details.open) details.querySelector("summary").click();
    return details;
  };
  async function insertReference() {
    if (get("workspace-tools").hidden) get("app-tools-toggle").click();
    if (get("files-pane").hidden) get("tools-tab-files").click();
    const file = await waitFor(() => [...get("files-list").querySelectorAll("button")]
      .find(button => button.textContent.includes(fileName)), "the workspace file is listed");
    file.click();
    await waitFor(() => get("files-preview-content").textContent.includes(rawFile), "open the real Files preview");
    get("files-insert").click();
    check(get("chat-question").value.includes(filePath), "Files adds the selected path to the actual chat draft");
  }

  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await waitFor(() => window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled, "the first active conversation initializes");
    await window.KagentModels.configure({provider:"deepseek", model:"deepseek-chat"});
    window.KagentChat.attachAssistant(workflow);
    type(draftNote);
    await insertReference();
    await tick();
    check(!reads.length, "the Files pane does not request research context");
    const context = research();
    const instructions = field("instructions");
    check(context?.localName === "details" && context.open && !instructions.open,
      "Research opens the context card with its instruction details collapsed");
    await waitFor(() => includes("model", "DeepSeek Chat") && includes("assistant", workflow.title) && includes("files", filePath),
      "Context reflects the active model, workflow and path inserted from Files");
    check(field("model").checkVisibility() && field("assistant").checkVisibility(),
      "model and assistant are readable before opening a disclosure");
    const delayed = await readFor(1);
    check(includes("files", "本机") && !context.textContent.includes(draftNote) && !context.textContent.includes(rawFile),
      "the context lists the path and host without copying draft or file content");

    const insertedText = get("chat-question").value;
    type("开始核对。\n" + insertedText);
    await waitFor(() => includes("files", filePath), "editing adjacent draft text preserves the Files reference");
    type(insertedText.replace(filePath, "C:\\Research\\manual.txt"));
    await waitFor(() => !includes("files", filePath), "editing the referenced line removes the original file reference");
    type(insertedText);
    await tick();
    check(!includes("files", filePath), "typing the same text does not recreate Files provenance");
    type(draftNote);
    await insertReference();
    openContext();
    await waitFor(() => includes("files", filePath), "reinserting from Files replaces the removed reference");

    await window.KagentChat.selectSession(null, 1);
    await window.KagentModels.configure({provider:"anthropic", model:"claude-sonnet-fixture"});
    window.KagentChat.attachAssistant(specialist);
    openContext();
    const second = await readFor(2);
    second.resolve(revision(2, 17, 17, "agents"));
    await waitFor(() => includes("session-revision", "17") && includes("project-revision", "17") &&
      includes("assistant", specialist.title) && /claude/iu.test(field("model")?.textContent),
      "the second conversation displays its own instruction pin, specialist and current model");
    check(!instructions.open && includes("status", "v17"), "the collapsed instruction summary identifies the pinned version");
    instructions.querySelector("summary").click();
    check(instructions.open && field("session-revision").checkVisibility(), "opening instruction details exposes both versions");
    for (const read of reads.filter(item => item.args.sessionId === 1)) read.resolve(revision(1, 91, 92, "wisp"));
    await tick();
    check(includes("session-revision", "17") && !includes("project-revision", "92") &&
      !includes("assistant", workflow.title) && !includes("files", filePath) && !context.textContent.includes(rawInstructions),
      "a late result from the first conversation cannot overwrite the second or expose raw project instructions");

    const readsBeforeRestore = reads.length;
    await window.KagentChat.selectSession(1, 2);
    openContext();
    check(!instructions.open, "returning to another session closes the prior session's instruction details");
    await waitFor(() => reads.slice(readsBeforeRestore).some(item => item.args.sessionId === 1 && item.args.projectPath === project.path),
      "the restored conversation requests current project metadata for its own session");
    for (const read of reads.slice(readsBeforeRestore).filter(item => item.args.sessionId === 1)) read.resolve(revision(1, 6, 28, "wisp"));
    await waitFor(() => includes("assistant", workflow.title) && includes("files", filePath) && includes("session-revision", "6") &&
      includes("project-revision", "28") && includes("origin", ".wisp/WISP.md"),
      "restoring the saved draft restores its workflow and file reference and distinguishes pinned and latest revisions");
    check(delayed.args.sessionId === 1 && get("chat-question").value.includes(filePath) &&
      !context.textContent.includes(rawInstructions) && !window.chatRequests.length,
      "reading Context neither reveals instruction content nor submits the draft");

    const update = reads.length;
    document.dispatchEvent(new CustomEvent("kagent:project-context-updated", {detail:{projectPath:project.path, sessionId:1}}));
    const failed = await waitFor(() => reads[update], "saving project instructions invalidates the visible metadata");
    failed.reject(Error(rawInstructions));
    await waitFor(() => !field("retry").hidden, "a failed instruction lookup can be retried");
    check(!context.textContent.includes(rawInstructions), "the read error also keeps raw backend text out of the sidebar");
    instructions.querySelector("summary").click();
    check(instructions.open && field("retry").checkVisibility(), "the visible retry action is reachable through the instruction summary");
    field("retry").click();
    const retry = await waitFor(() => reads[update + 1], "retry sends another scoped instruction metadata request");
    retry.resolve(revision(1, 6, 29, "wisp"));
    await waitFor(() => includes("session-revision", "6") && includes("project-revision", "29") && field("retry").hidden,
      "retry updates the project version without replacing the conversation's pin");

    field("settings").click();
    await waitFor(() => get("workspace-settings").open && !document.querySelector('[data-settings-section="project-context"]').hidden,
      "the Context settings action opens the existing project instructions editor");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
