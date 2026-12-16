"use strict";

(() => {
  const tr = (zh, en) => window.KagentLocale.text(zh,en);
  const label = value => Array.from(String(value ?? "").replace(/[\s\p{Cc}]+/gu," ").trim()).slice(0,512).join("");
  const levels = {
    bibliography:["仅题录","Title and metadata only"], abstract:["摘要","Abstract"],
    fulltext_excerpt:["全文节选","Full-text excerpt"],
  };
  const categories = {
    literature:["文献","Literature"], analysis:["分析","Analysis"],
    hypothesis:["假设","Hypothesis"], workflow:["Agent 协作","Agent exchange"],
  };
  const kindName = kind => tr(...categories[kind]);
  const key = ref => ref.kind + ":" + ref.id;

  function literature(turn, project, add) {
    // Only the host can establish project ownership for a historical source.
    const binding = turn.desk_literature;
    if (binding?.project !== project) return;
    const evidence = turn.research_tool?.source_evidence;
    const claims = evidence?.project === project ? evidence.claims || [] : [];
    const excerpts = evidence?.project === project ? evidence.sources || [] : [];
    const assessment = turn.claim_assessment;
    for (const source of binding.sources) {
      const level = levels[source.level];
      const readable = ["abstract","fulltext_excerpt"].includes(source.level);
      const marked = field => assessment?.claims?.some(status => status[field]?.includes(source.id));
      const counter = marked("contrary_source_ids") ?? claims.some(claim => claim.evidence?.some(item =>
        item.source_id === source.id && item.relation === "contradicts"));
      const missing = marked("missing_source_ids") ?? claims.some(claim =>
        claim.missing_source_ids?.includes(source.id));
      const unchecked = assessment?.unreviewed_ids?.includes(source.id);
      const partialReview = assessment?.uncovered && !assessment.unreviewed_ids?.length;
      const clipped = marked("truncated_source_ids");
      const flags = [level ? tr(...level) : tr("深度未知","Depth unknown")];
      const matches = excerpts.filter(item => item.id === source.id);
      const saved = matches.length === 1 && matches[0].level === source.level ? matches[0] : null;
      const retained = Boolean(saved?.text?.trim());
      if (readable && !retained) flags.push(tr("回执未留存原文","No text retained in receipt"));
      else if (readable && saved?.truncated) flags.push(tr("回执原文已截断","Text truncated in receipt"));
      else if (clipped) flags.push(tr("综述所用原文已截断","Passage used in synthesis truncated"));
      if (missing) flags.push(tr("引用该文的主张缺少原文依据","A claim citing this source lacks a verified passage"));
      if (unchecked) flags.push(tr("有引用缺少逐句核对记录","Citation without claim review"));
      if (partialReview) flags.push(tr("综述部分正文缺少逐句核对记录","Review contains unchecked text"));
      if (counter) flags.push(tr("有相反证据标注","Counterevidence flagged"));
      const title = label(source.title) || tr("文献","Source") + " " + source.id;
      add({kind:"literature",id:turn.request_id + "/" + source.id,title,
        note:"[" + source.id + "] " + flags.join(" · "),
        attention:Boolean(!readable || !retained || saved?.truncated || clipped || missing || unchecked || partialReview || counter),
        requestId:turn.request_id,number:source.id,turn,urls:source.urls});
    }
  }

  function workflow(turn, project, add) {
    const calls = turn.execution_trace?.steps?.filter(step => step.dispatch?.project === project);
    if (!calls?.length) return;
    const {workflow, specialist} = calls[0].dispatch;
    const done = calls.filter(step => step.state === "succeeded").length;
    const missing = turn.execution_trace.omitted_steps || 0;
    const reason = turn.agent_run?.stop_reason;
    const incomplete = Boolean(reason && reason !== "completed");
    const note = [tr("已派发步骤回复","Dispatched steps answered") + " " + done + "/" + calls.length];
    if (incomplete) note.unshift(tr("流程未完成","Workflow incomplete"));
    if (missing) note.push(tr("有省略步骤","Steps omitted"));
    add({kind:"workflow",id:turn.request_id,title:label(workflow?.name || specialist?.name || turn.user),
      requestId:turn.request_id,calls,note:note.join(" · "),attention:incomplete || done !== calls.length || missing > 0});
  }

  function analysis(run, add) {
    const receipt = run.receipt;
    const verified = window.KagentHypothesisResult.verified(run);
    let summary;
    if (verified) {
      const metrics = Object.entries(receipt.metrics || {}).slice(0,3).map(([k,v]) => k + " " + v);
      summary = [tr("已完成","Completed"),...metrics,receipt.artifacts?.length &&
        tr(receipt.artifacts.length + " 个产物",receipt.artifacts.length + " outputs")].filter(Boolean).join(" · ");
    } else {
      const states = {succeeded:["摘要待核对","Hashes unconfirmed"],running:["运行中","Running"],
        timed_out:["已超时","Timed out"],failed:["运行失败","Failed"]};
      summary = [tr(...(states[receipt?.status] || ["等待回执","Awaiting receipt"])),receipt?.error].filter(Boolean).join(" · ");
    }
    add({kind:"analysis",id:run.run_id,run,title:label(run.recipe.name + " · " + run.recipe.script),
      note:[summary,run.recipe.host,run.run_id].filter(Boolean).join(" · "),attention:!verified});
  }

  function collect(scope, turns, runs, plans) {
    const records = new Map();
    const ambiguous = new Set();
    function add(record) {
      const id = key(record);
      if (records.has(id)) ambiguous.add(id);
      records.set(id,record);
    }
    const matches = row => row.project === scope.projectPath && row.session_id === scope.sessionId;
    const scopedRuns = runs.filter(matches);
    for (const run of scopedRuns) analysis(run,add);
    for (const plan of plans.filter(matches)) {
      const run = scopedRuns.find(row => row.run_id === plan.plan_id);
      const finished = window.KagentHypothesisResult.verified(run);
      add({kind:"hypothesis",id:plan.plan_id,plan,title:label(plan.phenomenon),attention:true,
        note:finished ? tr("已有计算结果，需人工判断","Results available for review") :
          tr("待验证 · 查看预测与依据","Unverified · Inspect predictions and evidence")});
    }
    const questions = turns.filter(t => t.request_id && t.mode !== "replay").reverse();
    for (const turn of questions) {
      workflow(turn,scope.projectPath,add);
      literature(turn,scope.projectPath,add);
    }
    for (const id of ambiguous) records.delete(id);
    return records;
  }
  window.KagentDeskRecords = {collect,kindName,key};
})();
