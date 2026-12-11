module.exports = async function checkComposerFiles() {
  const get = id => document.getElementById(id);
  const check = (condition, message) => { if (!condition) throw Error(message); };
  const waitFor = async (condition, message) => {
    for (let attempt = 0; attempt < 120; attempt++) {
      const result = condition();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  };
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const project = {name:"素材测试",path:"C:\\Research\\Graphs"};
  const first = {name:"local rows.csv",path:`${project.path}\\uploads\\local rows.csv`};
  const remove = {name:"remove.txt",path:`${project.path}\\uploads\\remove.txt`};
  const existing = {name:"project-notes.md",path:`${project.path}\\project-notes.md`};
  const late = {name:"from-old-conversation.tsv",path:`${project.path}\\uploads\\from-old-conversation.tsv`};
  const failed = "rejected-file.zip";
  const remoteHost = "node-a";
  const remoteDir = "/srv/results";
  const remote = {name:"remote-data.tsv",path:`${remoteDir}/remote-data.tsv`};
  const rawText = "PRIVATE_PREVIEW_FIXTURE";
  const original = "请核对这次任务中的记录范围。";
  const nextDraft = "这是第二段未发送的消息。";
  const picks = [];
  const previews = [];
  let deferPreview = false;
  let finishPreview;
  const pickResult = (files, failures = []) => ({files,failures});
  const list = (path, file) => ({path,parent:null,truncated:false,entries:[{...file,kind:"file",size:18,modified:null}]});
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "select_composer_files") return new Promise(resolve => picks.push({args,resolve}));
    if (command === "watch_resources" && args.host === remoteHost) return 81;
    if (command === "workspace_research_overview") return {tasks:[],artifacts:[],truncated:false};
    if (command === "get_project_context") return {session_id:args.sessionId,session_revision:null,revision:null};
    if (command === "workspace_list_files") {
      if (args.host === null && args.path === project.path) return list(project.path, existing);
      if (args.host === remoteHost) return list(remoteDir, remote);
      throw Error("Unexpected listing " + JSON.stringify(args));
    }
    if (command === "workspace_preview_file") {
      previews.push(args);
      if (deferPreview) {
        deferPreview = false;
        return new Promise(resolve => { finishPreview = () => resolve({kind:"text",content:"Stale preview",truncated:false}); });
      }
      return {kind:"text",content:rawText,truncated:false};
    }
    return invoke(command, args);
  };

  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await waitFor(() => window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled,
      "the first composer initializes in the project");
    await window.KagentFleet.connectHost(remoteHost, "remote/kagent_tmux.py");
    const input = get("chat-question");
    const toggle = get("chat-templates-toggle");
    const tools = get("workspace-tools");
    const card = path => cards().find(element => element.dataset.filePath === path);
    const cards = () => [...(get("chat-file-references")?.querySelectorAll(".chat-file-reference") || [])];
    const type = value => {
      input.value = value;
      input.dispatchEvent(new Event("input", {bubbles:true}));
    };
    const add = id => {
      const button = get(`chat-add-${id}`);
      check(button && !button.disabled, `Add offers the ${id} action for a project conversation`);
      toggle.click();
      button.click();
    };
    const userReply = () => get("chat-log").querySelector(".chat-turn:last-child .chat-user");

    type(original);
    add("local-file");
    const firstPick = await waitFor(() => picks[0], "the Add action invokes the multi-file native chooser");
    check(firstPick.args.projectPath === project.path && firstPick.args.sessionId === 1 &&
      input.value === original && !cards().length && !window.chatRequests.length, "the picker binds to the current conversation without editing or sending the draft");
    firstPick.resolve(pickResult([first, remove], [{name:failed,error:"复制失败"}]));
    await waitFor(() => cards().length === 2 && card(first.path) && card(remove.path),
      "both successfully imported paths appear as removable cards");
    check(card(first.path).dataset.fileHost === "" && card(first.path).textContent.includes(first.name) &&
      get("chat-file-status").textContent.includes(failed) && !cards().some(node => node.textContent.includes(failed)) &&
      input.value === original && !previews.length && !window.chatRequests.length,
      "local imports list successful names and partial failure without reading imported bytes or changing the draft");
    card(remove.path).querySelector(".chat-file-remove").click();
    check(!card(remove.path) && cards().length === 1 && input.value === original,
      "the remove button drops just that selected file and preserves the text");

    add("local-file");
    const cancelledPick = await waitFor(() => picks[1], "the chooser can be opened again");
    cancelledPick.resolve(pickResult([]));
    await tick();
    check(cards().length === 1 && card(first.path) && input.value === original,
      "cancelling keeps the previously staged file and draft text");

    const selectFromFiles = async (file, host) => {
      const row = await waitFor(() => [...get("files-list").querySelectorAll("button")]
        .find(button => button.textContent.includes(file.name)), `the Files chooser lists ${file.name}`);
      const dialog = get("files-preview");
      if (!host) {
        deferPreview = true;
        row.click();
        await waitFor(() => finishPreview, "the first preview is in flight");
        check(dialog.matches(":modal") && dialog.contains(document.activeElement), "a single click opens and focuses the preview immediately");
        dialog.dispatchEvent(new Event("cancel", {cancelable:true}));
        check(!dialog.open && document.activeElement === row, "Escape dismisses the viewer and returns to its tree entry");
      }
      row.click();
      await waitFor(() => get("files-preview-content").textContent.includes(rawText), "explicitly selecting a row opens its file preview");
      if (!host) { finishPreview(); await tick(); }
      const bounds = dialog.getBoundingClientRect();
      check(dialog.matches(":modal") && get("files-preview-content").textContent === rawText &&
        bounds.width > 200 && bounds.left >= 0 && bounds.right <= innerWidth && bounds.top >= 0 && bounds.bottom <= innerHeight,
        "only the current file is shown in a dialog that fits the viewport");
      get("files-insert").click();
      await waitFor(() => card(file.path), "Files inserts a card for the selected path");
      check(card(file.path).dataset.fileHost === (host || "") && previews.at(-1).path === file.path && previews.at(-1).host === host &&
        input.value === original && !window.chatRequests.length && !card(file.path).textContent.includes(rawText),
        "the reference includes the exact file and host with no preview text in the draft or card");
      check(!dialog.open && tools.hidden === (innerWidth < 1000) && document.activeElement === input,
        "staging restores composer focus and closes only the compact Files picker");
    };

    add("project-file");
    await selectFromFiles(existing, null);
    if (tools.hidden) add("project-file");
    const host = get("tools-host");
    await waitFor(() => [...host.options].some(option => option.value === remoteHost), "registered SSH host is available in Files");
    host.value = remoteHost;
    host.dispatchEvent(new Event("change", {bubbles:true}));
    await selectFromFiles(remote, remoteHost);
    if (!tools.hidden) get("tools-close").click();
    check(picks.length === 2 && cards().length === 3 && input.value === original,
      "existing local and SSH references share the draft without opening a native chooser or appending text yet");

    const context = get("research-context");
    get("app-tools-toggle").click();
    get("tools-tab-research").click();
    if (!context.open) context.querySelector("summary").click();
    const contextFiles = get("research-context-files");
    await waitFor(() => [first,existing,remote].every(file => contextFiles.textContent.includes(file.path)) &&
      contextFiles.textContent.includes(remoteHost), "Research Context lists all staged local and SSH references in the current conversation");
    check(!contextFiles.textContent.includes(rawText) && !contextFiles.textContent.includes(remove.path),
      "Context summarizes selected paths without revealing file preview bytes or removed references");
    get("tools-close").click();

    add("local-file");
    const delayedPick = await waitFor(() => picks[2], "the conversation starts another native picker");
    await window.KagentChat.selectSession(null, 1);
    const session = window.KagentChat.sessionId;
    check(session !== 1 && !cards().length && !input.value, "a new conversation starts without the first draft's attachments");
    type(nextDraft);
    delayedPick.resolve(pickResult([late]));
    await tick();
    check(!cards().length && input.value === nextDraft && delayedPick.args.sessionId === 1,
      "a delayed result cannot inject selected files into the new active conversation");
    await window.KagentChat.selectSession(1, session);
    await waitFor(() => cards().length === 3 && [first,existing,remote].every(file => card(file.path)),
      "returning to the original conversation restores exactly its last acknowledged selections");
    check(input.value === original && !card(late.path) && !window.chatRequests.length,
      "the restored text remains editable and never auto-submits");

    for (const command of ["检索文献：graph networks", "导出研究报告"]) {
      type(command);
      check(get("chat-send").disabled && !get("literature-hint").hidden &&
        get("literature-hint").textContent.includes("移除草稿中的文件引用") && cards().length === 3,
        "a command requiring a standalone message explains why Send is disabled and keeps the staged references");
    }
    type(original);
    get("chat-form").requestSubmit();
    const request = await waitFor(() => window.chatRequests[0], "explicit Send submits the staged file paths with the draft");
    check(window.chatRequests.length === 1 && request.question.startsWith(original) &&
      request.question.includes(`文件路径（本机）\n${first.path}`) && request.question.includes(`文件路径（本机）\n${existing.path}`) &&
      request.question.includes(`文件路径（${remoteHost}）\n${remote.path}`) &&
      [remove.path,late.path,failed,rawText].every(text => !request.question.includes(text)) &&
      !JSON.stringify(request).includes(rawText) && !request.files,
      "one normal chat send includes only explicitly staged paths and exact hosts, with no file bytes or removed selections");
    request.complete({user:request.question,answer:"完成核对",mode:"local",evidence:[]});
    await waitFor(() => !cards().length && userReply()?.textContent.includes(original), "delivery clears the sent cards and renders the reply");
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST",body:String(error.stack || error)});
  }
};
