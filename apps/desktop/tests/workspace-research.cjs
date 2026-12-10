module.exports = async function checkWorkspaceResearch() {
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
  const visible = node => node?.getClientRects().length && getComputedStyle(node).visibility === "visible";
  const button = (root, label) => [...(root?.querySelectorAll("button") || [])]
    .find(node => visible(node) && node.textContent.includes(label));

  const project = {name:"基准评测", path:"C:\\Research\\Benchmarks"};
  const otherProject = {name:"另一项目", path:"C:\\Research\\Different"};
  const host = "research-fixture";
  const requestId = "ea5eb943-5c0d-4da9-9cf3-35a122c57ae6";
  const otherId = "71d3b4ba-7f8b-417f-a3fa-639e655077d5";
  const planId = "plan-fixture";
  const operation = "job-fixture";
  const planTitle = "基准验证任务";
  const reportTitle = "基准验证报告";
  const reportDirectory = project.path + "\\reports";
  const reportPath = reportDirectory + "\\benchmark.md";
  const reportText = "# 基准验证报告\n\n记录：数据划分存在差异。";
  const failure = "远端运行环境超时";
  const remoteOutput = "最后一条终端记录：采样终止";
  const secondSessionTitle = "第二会话任务";
  const otherProjectTitle = "另一项目任务";
  const chosenPaper = "目标条目：评测切分协议";
  const otherPaper = "另一答复中的同编号来源";

  const makeTask = (id, title) => ({id, title, kind:"plan", state:"failed", total:2, finished:2, hosts:[host], evidence_count:1});
  const scopes = new Map([
    [project.path + ":1", {tasks:[makeTask(planId, planTitle)], artifacts:[{
      id:"report-fixture", kind:"report", title:reportTitle, path:reportPath, host:null, task_id:planId,
      operation:null, request_id:requestId, available:true,
    }], truncated:false}],
    [project.path + ":2", {tasks:[makeTask("other-session-plan", secondSessionTitle)], artifacts:[], truncated:false}],
    [otherProject.path + ":2", {tasks:[makeTask("other-project-plan", otherProjectTitle)], artifacts:[], truncated:false}],
  ]);
  const overviewCalls = [];
  const previews = [];
  const listings = [];
  const original = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (name, args) => {
    if (name === "workspace_research_overview") {
      overviewCalls.push(args);
      return scopes.get(args.projectPath + ":" + args.sessionId) ?? {tasks:[], artifacts:[], truncated:false};
    }
    if (name === "research_plan") {
      const task = [...scopes.values()].flatMap(scope => scope.tasks).find(entry => entry.id === args.taskId);
      if (!task) throw Error("Unexpected research plan " + args.taskId);
      return {task_id:task.id, topic:task.title, project:task.id === "other-project-plan" ? otherProject.path : project.path,
        phase:"失败", control:{revision:0,state:"active",events:[]},
        steps:[{ordinal:1,kind:"literature",state:"succeeded",dependencies:[]},
          {ordinal:2,kind:"metrics",state:"failed",host,workdir:"/srv/benchmarks",operation,reason:failure,dependencies:[1]}],
        provenance:[],comparisons:[],report:null,source_urls:[]};
    }
    if (name === "terminal_snapshot" && args.host === host) return [{
      operation_id:operation, session:"fixture", workdir:"/srv/benchmarks", command:"fixture", screen:remoteOutput, exit_code:1,
    }];
    if (name === "workspace_preview_file") {
      previews.push(args);
      if (args.host === null && args.path === reportPath) return {kind:"text", content:reportText, truncated:false};
      throw Error("Unexpected report preview location");
    }
    if (name === "workspace_list_files") {
      listings.push(args);
      const entries = args.path === reportDirectory ? [{name:"benchmark.md",path:reportPath,kind:"file",size:80,modified:null}] : [];
      return {path:args.path, parent:null, entries, truncated:false};
    }
    return original(name, args);
  };

  function turn(id, question, paper, doi) {
    const first = "https://doi.org/10.1234/fixture-first";
    const second = "https://doi.org/10.1234/" + doi;
    return {user:question, request_id:id, mode:"model", action:"research", source_urls:[first, second], evidence:[],
      answer:["科研回答 · Crossref", "该报告参考了核验记录 [2]。", "", "来源", "[1] 综述记录 · 题录", "DOI：" + first,
        "[2] " + paper + " · 摘要", "DOI：" + second].join("\n"),
      research_tool:{label:"Crossref",status:"succeeded",continuation_project:project.path,
        synthesis_sources:[{id:2,level:"摘要",text_truncated:false}]}};
  }

  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    check(!await window.KagentFleet.connectHost(host, "remote/kagent_tmux.py"), "configure the SSH fixture");
    const question = "核对基准评测证据";
    window.turns.push(turn(otherId, "较早的答复", otherPaper, "fixture-other"), turn(requestId, question, chosenPaper, "fixture-chosen"));
    await window.KagentChat.selectSession(1, 1);
    const pane = get("research-pane");
    const tab = get("tools-tab-research");
    check(pane && tab?.getAttribute("role") === "tab", "the workspace exposes Research in its existing tools sidebar");
    const research = () => get("research-evidence");
    const progress = () => get("research-progress");
    const artifacts = () => get("research-artifacts");
    const row = [...get("chat-log").querySelectorAll(".chat-turn")]
      .find(item => item.querySelector(".chat-user")?.textContent === question);
    const citation = row?.querySelector(".answer-prose .citation-jump");
    check(citation?.textContent === "[2]", "the saved bibliography generates the original inline citation");
    citation.click();
    const evidence = await waitFor(() => {
      const item = document.activeElement?.closest('.research-citation[data-citation-number="2"]');
      return visible(pane) && research()?.contains(item) && item.open && item.hasAttribute("data-selected") &&
        item.textContent.includes(chosenPaper) && item;
    }, "the inline citation selects the exact evidence row in the Research panel");
    check(tab.getAttribute("aria-selected") === "true" && !evidence.textContent.includes(otherPaper),
      "the same bibliography number in another answer cannot take the focus");
    const returnButton = await waitFor(() => button(research().querySelector(".research-citation[data-selected]"), "返回引用处"),
      "selected evidence offers a return to the exact citation");
    returnButton.click();
    await waitFor(() => document.activeElement === citation, "return from the Research evidence focuses the original inline citation");

    if (get("workspace-tools").hidden) get("app-tools-toggle").click();
    if (!visible(pane)) tab.click();
    const files = get("tools-tab-files");
    tab.focus();
    tab.dispatchEvent(new KeyboardEvent("keydown", {key:"Home", bubbles:true, cancelable:true}));
    check(document.activeElement === files && visible(get("files-pane")), "Home selects the first tools tab from Research");
    files.dispatchEvent(new KeyboardEvent("keydown", {key:"End", bubbles:true, cancelable:true}));
    check(document.activeElement === tab && visible(pane), "End selects Research at the end of the tools tab list");
    await waitFor(() => get("research-task-select")?.value === planId && progress().textContent.includes(planTitle),
      "load and select the active session's recorded plan");
    const terminal = await waitFor(() => button(progress(), "打开终端"), "the failed step offers its registered SSH terminal");
    check(progress().textContent.includes(failure) && progress().textContent.includes(host), "show the failed result and its real host");
    terminal.click();
    const remote = await waitFor(() => {
      const screen = document.querySelector(`[aria-label="${host}"] .screen`);
      return visible(screen) && screen.textContent.includes(remoteOutput) && screen;
    }, "a failed SSH step switches to the matching terminal and its output");
    check(get("tools-host").value === host && document.activeElement === remote && get("tools-tab-terminals").getAttribute("aria-selected") === "true",
      "the terminal shortcut selects the failed step's exact host");

    tab.click();
    const preview = await waitFor(() => artifacts()?.textContent.includes(reportTitle) && button(artifacts(), "预览"),
      "load the saved report artifact from the active scope");
    preview.click();
    await waitFor(() => visible(pane) && pane.querySelector(".research-preview-body")?.textContent.includes("记录：数据划分存在差异。"),
      "the report opens a readable preview of the exact saved file");
    check(previews.some(args => args.path === reportPath && args.host === null), "preview uses the stored local artifact path");
    button(pane, "关闭预览").click();
    const locate = await waitFor(() => button(artifacts(), "打开目录"), "saved report offers its containing directory");
    locate.click();
    await waitFor(() => visible(get("files-pane")) && get("files-path").value === reportDirectory &&
      get("files-list").textContent.includes("benchmark.md"), "open the report's real folder in the local Files tab");
    check(get("tools-host").value === "" && listings.some(args => args.host === null && args.path === reportDirectory),
      "locating a local report drops the previously selected SSH host");

    tab.click();
    await window.KagentChat.selectSession(null, 1);
    await waitFor(() => get("workspace-tools").hidden && get("tools-tab-files").getAttribute("aria-selected") === "true",
      "the new conversation starts with the right dock closed on Files");
    get("app-tools-toggle").click();
    tab.click();
    await waitFor(() => visible(pane) && progress()?.textContent.includes(secondSessionTitle), "open Research in the second session");
    check(!pane.textContent.includes(planTitle) && !pane.textContent.includes(chosenPaper) && !pane.textContent.includes(reportTitle),
      "the second session exposes none of the first session's research records");
    const projectPaper = "第一项目绑定的证据";
    const legacyPaper = "未记录项目的历史证据";
    const legacy = turn("4da57223-b629-4257-9eb7-60be04a85773", "历史核验", legacyPaper, "fixture-legacy");
    delete legacy.research_tool.continuation_project;
    window.turns.push(turn("70a90526-bb3b-4627-8a50-4d6699520069", "项目核验", projectPaper, "fixture-project"), legacy);
    await window.KagentChat.selectSession(2, 2);
    await waitFor(() => research().textContent.includes(projectPaper) && research().textContent.includes(legacyPaper),
      "the current project and unbound legacy citations are both available in the second session");
    window.KagentNavigation.openWorkspace(otherProject);
    if (get("workspace-tools").hidden) get("app-tools-toggle").click();
    tab.click();
    await waitFor(() => visible(pane) && progress()?.textContent.includes(otherProjectTitle), "Research refreshes for the newly opened project");
    check(!pane.textContent.includes(secondSessionTitle) && !pane.textContent.includes(reportTitle) &&
      [[project.path,1], [project.path,2], [otherProject.path,2]].every(([projectPath, sessionId]) =>
        overviewCalls.some(args => args.projectPath === projectPath && args.sessionId === sessionId)),
      "every overview is retrieved for the active project and session, and no previous result carries over");
    check(get("chat-log").textContent.includes(projectPaper) && !research().textContent.includes(projectPaper) &&
      research().textContent.includes(legacyPaper), "changing project hides other-project evidence while retaining unbound session citations and history");
    check(!window.chatRequests.length && !get("task-history").open, "reading Research context does not submit a message or open task history");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
