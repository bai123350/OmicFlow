module.exports = async function checkWorkspaceArtifactProvenance() {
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

  const project = {name:"可追溯的资料",path:"C:\\Research\\Provenance"};
  const host = "provenance-fixture";
  const planId = "provenance-plan";
  const reportRequest = "a8bb7cdb-adab-45dc-a1c1-3aaefd9d0279";
  const summaryRequest = "dce41563-5354-4cbe-96a9-6dd641ab7c05";
  const otherRequest = "c6310ead-325f-45ef-920e-e7f525462384";
  const nearbyRun = "another-metrics";
  const remoteRun = "remote-metrics";
  const sha = "ba1918890d05ed452ada12accc62e3b4418f4a13c486d1331da313a45e425b88";
  const question = "归纳第一批资料";
  const otherQuestion = "归纳第二批资料";
  const reportTitle = "可追溯的项目报告";
  const summaryTitle = "第一批资料总结";
  const liveTitle = "服务器上的运行指标";
  const otherMetricsTitle = "同一任务的另一组运行指标";
  const task = {id:planId,title:"核对资料来源流程",kind:"plan",state:"succeeded",total:2,finished:2,hosts:[host],evidence_count:0};
  const artifact = (id, kind, title, path, details = {}) =>
    ({id,kind,title,path,host:null,task_id:null,operation:null,request_id:null,available:true,verified_sha256:null,...details});
  const rows = [
    artifact("report-fixture", "report", reportTitle, `${project.path}\\report.md`, {task_id:planId,request_id:reportRequest,verified_sha256:sha}),
    artifact("summary-fixture", "literature", summaryTitle, `${project.path}\\summary.md`, {request_id:summaryRequest,verified_sha256:sha}),
    artifact("live-fixture", "metrics", liveTitle, "/srv/check/live/metrics.csv", {host,task_id:planId,operation:remoteRun}),
    artifact("other-metrics-fixture", "metrics", otherMetricsTitle, "/srv/check/nearby/metrics.csv", {host,task_id:planId,operation:nearbyRun}),
  ];
  const details = {task_id:planId,topic:task.title,goal:task.title,project:project.path,phase:"已完成",
    control:{revision:0,state:"active",events:[]}, report:"已汇总项目记录。", source_urls:[], provenance:[],comparisons:[],
    steps:[{ordinal:1,kind:"metrics",state:"succeeded",host,operation:remoteRun,workdir:"/srv/check/live",dependencies:[]},
      {ordinal:2,kind:"metrics",state:"succeeded",host,operation:nearbyRun,workdir:"/srv/check/nearby",dependencies:[]}]};
  const planReads = [];
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "workspace_research_overview") {
      if (args.projectPath === project.path && args.sessionId === 1) return {tasks:[task],artifacts:rows,truncated:false};
      return {tasks:[],artifacts:[],truncated:false};
    }
    if (command === "research_plan") {
      planReads.push(args.taskId);
      if (args.taskId !== planId) throw Error("Unexpected plan " + args.taskId);
      return details;
    }
    return invoke(command, args);
  };

  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    check(!await window.KagentFleet.connectHost(host, "remote/kagent_tmux.py"), "register the SSH fixture");
    window.turns.push(
      {request_id:summaryRequest,user:question,answer:"这里是首批资料的原始答复。",mode:"model",action:"research",evidence:[]},
      {request_id:otherRequest,user:otherQuestion,answer:"这里是后来一批的答复。",mode:"model",action:"research",evidence:[]},
      {request_id:reportRequest,user:"导出研究报告",answer:"已保存项目报告。",mode:"local",action:"job_report",evidence:[]},
    );
    await window.KagentChat.selectSession(1, 1);
    get("app-tools-toggle").click();
    get("tools-tab-research").click();
    const display = title => [...get("research-pane").querySelectorAll(".research-artifact")]
      .find(item => item.querySelector("h4")?.textContent === title);
    const control = (item, key) => item.querySelector(`[data-research-focus="${key}"]`);

    const report = await waitFor(() => display(reportTitle), "load the current project's report artifact");
    check(report.dataset.artifactKind === "report" && report.dataset.artifactIntegrity === "verified-local" &&
      report.querySelector(".research-integrity")?.title === `SHA-256 ${sha}`,
      "the report identifies its recorded artifact type and verified local file");
    const reportTask = control(report, "artifact-task:report-fixture");
    check(reportTask, "the report offers the specific task which produced it");
    const beforeReport = planReads.length;
    reportTask.click();
    await waitFor(() => get("task-history").open && planReads.slice(beforeReport).includes(planId),
      "the report opens the matching plan in existing task history");
    get("task-history-close").click();

    const summary = display(summaryTitle);
    const summaryReply = control(summary, "artifact-reply:summary-fixture");
    check(summaryReply, "the saved summary offers its source chat reply");
    summaryReply.click();
    await waitFor(() => document.activeElement?.closest(".chat-turn")?.querySelector(".chat-user")?.textContent === question,
      "the summary jumps to its own request in chat even when a newer reply is present");

    if (get("workspace-tools").hidden) get("app-tools-toggle").click();
    if (get("research-pane").hidden) get("tools-tab-research").click();
    const live = await waitFor(() => display(liveTitle), "load both live operations' metric artifacts");
    const nearby = display(otherMetricsTitle);
    check(live.dataset.artifactIntegrity === "recorded-remote" && live.dataset.artifactOperation === remoteRun &&
      nearby?.dataset.artifactIntegrity === "recorded-remote" && nearby.dataset.artifactOperation === nearbyRun &&
      !live.querySelector(".research-integrity")?.title.includes(sha) && display(summaryTitle)?.dataset.artifactIntegrity === "verified-local",
      "live SSH files are distinguished by their recorded operations, with checksum verification reserved for the local deliveries");
    const showOperation = control(live, "artifact-operation:live-fixture");
    check(showOperation, "the live metric links to its recorded operation");
    showOperation.click();
    await waitFor(() => {
      const step = document.activeElement?.closest("#research-progress .research-step");
      return step?.dataset.operationId === remoteRun && step.textContent.includes("/srv/check/live");
    }, "the metric link focuses its exact operation, not the nearby run");

    control(display(reportTitle), "artifact-task:report-fixture").click();
    await waitFor(() => get("task-history").open, "the report's scoped task history is open when the session starts switching");
    await window.KagentChat.selectSession(null, 1);
    await waitFor(() => !get("task-history").open, "switching chats closes task details opened from the old artifact");
    if (get("workspace-tools").hidden) get("app-tools-toggle").click();
    if (get("research-pane").hidden) get("tools-tab-research").click();
    await waitFor(() => !display(reportTitle) && !display(summaryTitle) && !display(liveTitle),
      "provenance actions do not carry artifacts across chat sessions");
    check(!get("task-history").open && !window.chatRequests.length, "provenance navigation neither sends a message nor leaves stale task history open");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
