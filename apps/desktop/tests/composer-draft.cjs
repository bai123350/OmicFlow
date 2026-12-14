module.exports = async function checkComposerDraft() {
  const get = id => document.getElementById(id);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const waitFor = async (condition, message) => {
    for (let attempt = 0; attempt < 120; attempt++) {
      const result = condition();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  };
  const project = {name:"草稿恢复示例",path:"C:\\Research\\Drafts"};
  const staged = {name:"staged.csv",path:`${project.path}\\staged.csv`};
  const inline = {name:"inline.md",path:`${project.path}\\inline.md`};
  const workflow = {kind:"workflow",id:"draft-workflow",title:"例证核验工作流"};
  const historyQuery = "research methods";
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "select_composer_files") return {files:[staged],failures:[]};
    if (command === "workspace_list_files" && args.host === null && args.path === project.path) {
      return {path:project.path,parent:null,truncated:false,entries:[{...inline,kind:"file",size:12,modified:null}]};
    }
    if (command === "workspace_preview_file" && args.host === null && args.path === inline.path) {
      return {kind:"text",content:"Fixture local file",truncated:false};
    }
    return invoke(command, args);
  };

  try {
    await projectDocument();
    window.turns.push({request_id:crypto.randomUUID(),user:"已保存的讨论",mode:"local",evidence:[],
      answer:"历史讨论中的一段记录。\n\n".repeat(30)});
    window.turns.push({request_id:crypto.randomUUID(),user:"已保存的目录查询",mode:"local",action:"research",evidence:[],
      answer:"PubMed 文献检索\n未找到匹配题录。", execution_trace:{elapsed_ms:200,steps:[{
        id:1,source:"research",label:"PubMed · 检索书目",state:"no_results",output:`检索词 · ${historyQuery}\n未找到匹配题录。`,
      }]}});
    window.KagentNavigation.openWorkspace(project);
    await waitFor(() => window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled,
      "the project opens an active research discussion");
    await window.KagentModels.configure({provider:"deepseek",model:"deepseek-chat"});
    const input = get("chat-question");
    const send = get("chat-send");
    const form = get("chat-form");
    const log = get("chat-log");
    const budget = get("review-max-iterations");
    const stop = get("chat-stop");
    const pick = get("chat-add-local-file");
    const type = value => {
      input.value = value;
      input.dispatchEvent(new Event("input", {bubbles:true}));
    };
    const users = message => [...log.querySelectorAll(".chat-user")].filter(node => node.textContent === message);
    const followsTail = () => log.scrollHeight > log.clientHeight && log.scrollHeight - log.clientHeight - log.scrollTop < 4;
    const req = index => waitFor(() => window.chatRequests[index], `chat sends request ${index + 1}`);
    const turn = (request, answer, stopped = false) => ({
      request_id:request.requestId,user:request.question,answer,action:"research",mode:"model",evidence:[],
      agent_run:{iterations:1,max_iterations:request.maxIterations || 10,tool_calls:0,
        stop_reason:stopped ? "user_stopped" : "completed"},
    });

    const first = "请核对记录的来源。";
    type(first);
    form.requestSubmit();
    check(input.value === "" && input.readOnly && send.disabled && users(first).length === 1,
      "accepting a new send immediately moves the message from the composer into one pending transcript row");
    form.requestSubmit();
    input.dispatchEvent(new KeyboardEvent("keydown", {key:"Enter",bubbles:true,cancelable:true}));
    const initial = await req(0);
    check(window.chatRequests.length === 1 && initial.question === first && users(first).length === 1 && followsTail(),
      "repeated submission is ignored while the scroll position follows the pending transcript row");
    initial.complete(turn(initial, "已核对原始来源。"));
    await waitFor(() => !input.readOnly && log.textContent.includes("已核对原始来源。"), "delivery finishes the pending transcript row");
    check(input.value === "" && users(first).length === 1 && followsTail(),
      "the successful send leaves an empty composer and keeps its one completed transcript row in view");

    type(" \t核对给定记录的范围。\n  保留这些缩进。  ");
    window.KagentChat.attachAssistant(workflow);
    budget.value = "7";
    budget.dispatchEvent(new Event("input", {bubbles:true}));
    get("chat-templates-toggle").click();
    pick.click();
    await waitFor(() => get("chat-file-references").querySelector("[data-file-path]"), "the draft has a staged native file card");
    get("app-tools-toggle").click();
    if (get("files-pane").hidden) get("tools-tab-files").click();
    const row = await waitFor(() => [...get("files-list").querySelectorAll("button")].find(button => button.textContent.includes(inline.name)),
      "standalone Files lists the inline reference");
    row.click();
    await waitFor(() => get("files-preview-content").textContent.includes("Fixture local file"), "Files shows the selected reference");
    get("files-insert").click();
    if (!get("workspace-tools").hidden) get("tools-close").click();
    type(input.value + "\n\n  ");
    const text = input.value;
    input.focus();
    input.setSelectionRange(4, 12, "backward");
    const exact = () => input.value === text && input.selectionStart === 4 && input.selectionEnd === 12 && input.selectionDirection === "backward";
    const restored = () => {
      const context = window.KagentChat.draftContext();
      return exact() && !input.readOnly && !get("review-budget").hidden && budget.value === "7" &&
        context.assistant?.title === workflow.title && context.files.length === 2 &&
        [inline, staged].every(file => context.files.some(item => item.path === file.path));
    };
    check(restored() && text.startsWith(" \t") && text.endsWith("\n\n  "),
      "the fixture starts with whitespace, a backward selection, a workflow, budget, and both kinds of file reference");

    async function tryDraftChanges() {
      window.KagentFiles.openFile(inline.path);
      await waitFor(() => get("files-preview-content").textContent.includes("Fixture local file"), "preview a file during send");
      const insert = get("files-insert");
      insert.click();
      check(input.value === "" && insert.disabled, "the independent file pane cannot overwrite a pending draft");
      if (!get("workspace-tools").hidden) get("tools-close").click();
      document.querySelector('[data-library="mcp"]').click();
      const command = await waitFor(() => get("library-body").querySelector('[data-command="PubMed摘要"]'), "sidebar command during send");
      command.click();
      check(input.value === "" && command.disabled, "sidebar commands cannot overwrite a pending draft");
      return command;
    }

    form.requestSubmit();
    const broken = await req(1);
    check(input.value === "" && broken.workflowId === workflow.id && broken.maxIterations === 7 &&
      [inline, staged].every(file => broken.question.split(file.path).length === 2),
      "the in-flight workflow sends the budget, assistant and each file once while keeping the composer empty");
    const command = await tryDraftChanges();
    broken.reject("模拟传输中断");
    await waitFor(restored, "transport failure restores exact whitespace, selection direction, workflow, budget and references");
    check(!command.disabled && !get("files-insert").disabled, "pending draft actions unlock after a failure");
    get("library-close").click();
    check(get("chat-error").textContent.includes("模拟传输中断") && users(broken.question).length === 1,
      "the transport failure remains represented in the transcript");

    form.requestSubmit();
    const retry = await req(2);
    check(retry.requestId === broken.requestId && retry.question === broken.question && retry.maxIterations === 7 &&
      input.value === "" && users(retry.question).length === 1,
      "retry reuses the same request identity and replaces the failed placeholder with one pending row");
    window.emitAgentControl({request_id:retry.requestId,can_stop:true});
    await waitFor(() => !stop.hidden, "the accepted workflow exposes the stop control");
    await tryDraftChanges();
    get("library-close").click();
    stop.click();
    const stopping = await waitFor(() => window.stopRequests[0], "Stop targets the current pending request");
    check(stopping.requestId === retry.requestId && input.value === "", "stopping leaves the composer empty until the receipt arrives");
    stopping.resolve(true);
    retry.complete(turn(retry, "已按要求停止核对。", true));
    await waitFor(restored, "a stopped receipt restores the exact draft and its controls");
    check(log.textContent.includes("已按要求停止核对。") && users(retry.question).length === 1,
      "stopping retains the transcript and does not duplicate the pending message");

    const historyRetry = await waitFor(() => log.querySelector(".pubmed-retry"), "the saved bibliographic receipt offers its own retry");
    input.focus();
    input.setSelectionRange(4, 12, "backward");
    historyRetry.click();
    const historyRequest = await req(3);
    check(exact() && historyRequest.question === `PubMed检索：${historyQuery}` && !historyRequest.workflowId && !historyRequest.maxIterations,
      "a history-triggered send uses its own query and leaves the unrelated composer selection and content in place");
    historyRequest.complete(turn(historyRequest, "已重新检索历史记录。"));
    await waitFor(() => restored() && log.textContent.includes("已重新检索历史记录。"),
      "completing a history action leaves all of the unrelated draft state intact");

    form.requestSubmit();
    const rerun = await req(4);
    check(rerun.requestId !== retry.requestId && rerun.question === retry.question && rerun.workflowId === workflow.id &&
      rerun.maxIterations === 7 && input.value === "", "resubmitting a stopped draft starts a new request with the same restored content");
    rerun.complete(turn(rerun, "重新提交后完成核对。"));
    await waitFor(() => !input.readOnly && log.textContent.includes("重新提交后完成核对。"), "the new request completes independently");
    const cleared = window.KagentChat.draftContext();
    check(input.value === "" && !budget.value && !cleared.assistant && !cleared.files.length,
      "successful delivery consumes the draft, budget, workflow and references");
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST",body:String(error.stack || error)});
  }
};
