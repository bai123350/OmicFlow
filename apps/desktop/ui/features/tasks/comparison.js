"use strict";

(() => {
  const panel = document.getElementById("plan-comparison");
  const items = document.getElementById("plan-comparison-items");
  const states = {comparable:"口径一致", incompatible:"口径不同", insufficient:"证据不足"};
  const splitStates = {
    declaration_only:"仅有划分声明", verified:"样本集合一致",
    different:"样本集合不同", insufficient:"样本集合待核验"
  };
  const observationStates = {verified:"指标样本与划分一致", different:"指标样本与划分不同", insufficient:"指标样本待核验"};
  const predictionStates = {verified:"预测与准确率逐样本一致", different:"预测与准确率逐样本不同", insufficient:"预测证据待核验"};
  const metadata = [
    ["数据集","dataset"], ["数据版本","dataset_version"], ["划分","split"],
    ["划分样本数","sample_count"], ["split.csv SHA-256","split_file_sha256"], ["样本集合 SHA-256","membership_sha256"],
    ["指标样本数","observed_sample_count"], ["指标样本集合 SHA-256","observed_membership_sha256"],
    ["预测核对数","prediction_checked_count"], ["预测不符数","prediction_mismatch_count"], ["predictions.csv SHA-256","predictions_file_sha256"],
    ["指标定义","definition"], ["单位","unit"], ["聚合方式","aggregation"],
    ["指标文件 SHA-256","metrics_sha256"], ["口径文件 SHA-256","manifest_sha256"]
  ];
  let taskId;
  let snapshot;

  function element(tag, text) {
    const node = document.createElement(tag);
    node.textContent = text;
    return node;
  }

  function measurements(metric, rowLabels) {
    const table = document.createElement("table");
    table.setAttribute("aria-label", metric.metric + (rowLabels ? " 基线与变体观测值" : " 各节点观测值"));
    const head = table.createTHead().insertRow();
    for (const label of [rowLabels ? "实验" : "节点", "观测数", "均值", "最小值", "最大值", "单位"]) {
      const cell = element("th", label);
      cell.scope = "col";
      head.append(cell);
    }
    const body = table.createTBody();
    for (const [i, row] of metric.rows.entries()) {
      const cells = body.insertRow();
      const host = document.createElement("th");
      host.scope = "row";
      host.append(rowLabels ? rowLabels[i] : window.OmicFlowProvenance.link(row.ordinal, row.host));
      cells.append(host);
      for (const key of ["n", "mean", "min", "max"]) {
        cells.insertCell().textContent = row.stats?.[key] ?? "—";
      }
      cells.insertCell().textContent = row.unit || "—";
    }
    const wrapper = document.createElement("div");
    wrapper.className = "comparison-table";
    wrapper.append(table);
    return wrapper;
  }

  function experimentRecords(rows, rowLabels) {
    const details = document.createElement("details");
    details.append(element("summary", "实验口径与来源文件"));
    for (const [i, row] of rows.entries()) {
      details.append(element("h5", rowLabels ? rowLabels[i] + " · " + row.host : row.host));
      const fields = document.createElement("dl");
      for (const [label, key] of metadata) {
        if (row[key] != null && row[key] !== "") fields.append(element("dt", label), element("dd", row[key]));
      }
      if (row.rate) {
        for (const [label, key] of [["分子","numerator"],["分母","denominator"],["分组","grouping"],["空值处理","missing"]]) {
          fields.append(element("dt", label), element("dd", row.rate[key]));
        }
      }
      details.append(fields.childElementCount ? fields : element("p", "尚无可核验的实验口径记录。"));
    }
    return details;
  }

  function card(metric, open, rowLabels) {
    const node = document.createElement("article");
    node.className = "metric-comparison";
    node.dataset.metric = metric.metric;
    node.dataset.status = metric.status;
    const header = document.createElement("header");
    header.append(element("h4", metric.metric), element("strong", states[metric.status] ?? "待核验"));
    const splitState = metric.split_verification ?? "declaration_only";
    const hasDeclaration = metric.rows.some(row => row.split);
    const label = splitState === "declaration_only" && !hasDeclaration
      ? "尚无划分记录" : splitStates[splitState] ?? splitStates.insufficient;
    const split = element("p", label);
    split.className = "comparison-split";
    split.dataset.verification = splitState;
    node.append(header, split);
    for (const [state, labels, className] of [
      [metric.observation_verification, observationStates, "comparison-observations"],
      [metric.prediction_verification, predictionStates, "comparison-predictions"]
    ]) {
      if (!state) continue;
      const result = element("p", labels[state] ?? labels.insufficient);
      result.className = className;
      result.dataset.verification = state;
      node.append(result);
    }
    if (metric.reasons.length) {
      const reasons = document.createElement("ul");
      reasons.className = "comparison-reasons";
      for (const reason of metric.reasons) reasons.append(element("li", reason));
      node.append(reasons);
    }
    node.append(measurements(metric, rowLabels));
    const details = experimentRecords(metric.rows, rowLabels);
    details.open = open;
    node.append(details);
    return node;
  }

  function hide() {
    taskId = snapshot = null;
    items.replaceChildren();
    panel.hidden = true;
  }

  function show(plan) {
    if (taskId !== plan.task_id) hide();
    taskId = plan.task_id;
    const metrics = plan.comparisons ?? [];
    const multipleNodes = plan.steps?.filter(step => step.kind === "metrics").length >= 2;
    panel.hidden = !metrics.length && !multipleNodes;
    const key = JSON.stringify([plan.project,window.KagentChat.sessionId,metrics]);
    if (snapshot === key) return;
    snapshot = key;
    const opened = new Set(Array.from(items.querySelectorAll("details[open]:not(.pair-audit)"), d => d.parentNode.dataset.metric));
    items.replaceChildren(...metrics.map(metric => {
      const node=card(metric, opened.has(metric.metric));
      if (metric.metric==="accuracy") node.append(window.OmicFlowPaired.panel(plan,metric));
      return node;
    }));
    if (!metrics.length && multipleNodes) {
      items.append(element("p", "此计划未指定对照指标。各节点的观测值可在下方步骤中查看。"));
    }
  }
  window.OmicFlowComparison = {show, hide, card};
})();
