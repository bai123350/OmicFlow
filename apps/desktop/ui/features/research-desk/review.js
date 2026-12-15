"use strict";

(() => {
  const {key,kindName} = window.KagentDeskRecords;
  const tr = (zh,en) => window.KagentLocale.text(zh,en);

  // Keep an explicit field list. A run also contains server paths and raw logs.
  function analysis(lines,run) {
    const receipt = run.receipt;
    lines.push(tr("输入别名","Input alias") + " · " + run.input,
      tr("运行参数","Parameters") + " · " + JSON.stringify(run.params),
      tr("登记脚本 SHA-256","Registered script SHA-256") + " · " + run.recipe.script_sha256,
      tr("回执","Receipt") + " · " + (receipt?.status || tr("未收到","Missing")));
    if (run.baseline_id) lines.push(tr("基线","Baseline") + " · " + run.baseline_id);
    if (receipt?.exit_code != null) lines.push(tr("退出码","Exit code") + " · " + receipt.exit_code);
    if (receipt?.script_sha256) lines.push(tr("运行脚本 SHA-256","Run script SHA-256") + " · " + receipt.script_sha256);
    if (receipt?.input_sha256) lines.push(tr("输入 SHA-256","Input SHA-256") + " · " + receipt.input_sha256);
    if (!window.KagentHypothesisResult.verified(run)) {
      lines.push(tr("待复核，未列出指标和产物。","Needs review. Metrics and artifacts withheld."));
      return;
    }
    lines.push(tr("指标","Metrics") + " · " + JSON.stringify(receipt.metrics || {}));
    for (const artifact of receipt.artifacts || []) {
      lines.push(tr("产物","Artifact") + " · " + artifact.name + " · SHA-256 " + artifact.sha256);
    }
  }

  function sheet(entry,category,question,records) {
    const lines = [tr("课题复核单","Study review") + " · " + entry.created_at];
    if (question && entry.kind !== "question") lines.push(tr("记录时的研究问题","Question at entry") + " · " + question);
    lines.push(tr("人工记录","Researcher entry") + " · " + category,entry.text,"",
      tr("关联记录（按本次读取）","Linked records as currently available"));
    for (const link of entry.links) {
      const record = records.get(key(link));
      lines.push("",kindName(link.kind) + " · " + (record?.title || link.title),link.id);
      if (!record) {
        lines.push(tr("原记录不可用","Original unavailable"));
        continue;
      }
      if (link.kind === "analysis") {
        analysis(lines,record.run);
        continue;
      }
      lines.push(record.note);
      if (link.kind === "literature") lines.push(...(record.urls || []));
      if (link.kind === "hypothesis" && record.plan.selected?.baseline_id) {
        lines.push(tr("基线","Baseline") + " · " + record.plan.selected.baseline_id);
      }
      if (link.kind === "workflow") {
        for (const {dispatch,state} of record.calls) {
          lines.push([dispatch.workflow?.step_id,dispatch.specialist?.name,state].filter(Boolean).join(" · "));
        }
      }
    }
    return lines.join("\n");
  }

  function panel(entry,category,question,records) {
    const details = document.createElement("details");
    details.className = "desk-review";
    details.translate = false;
    const summary = document.createElement("summary");
    summary.textContent = tr("查看复核单","View review sheet");
    const preview = document.createElement("pre");
    preview.textContent = sheet(entry,category,question,records);
    const status = document.createElement("p");
    status.setAttribute("role","status");
    status.textContent = tr("复制前请检查日志和参数中的敏感信息。","Check entries and parameters for sensitive information before copying.");
    const copy = document.createElement("button");
    copy.type = "button";
    copy.textContent = tr("复制复核单","Copy review sheet");
    copy.onclick = async () => {
      copy.disabled = true;
      try {
        await navigator.clipboard.writeText(preview.textContent);
        status.textContent = tr("已复制预览内容。","Preview copied.");
      } catch {
        status.textContent = tr("无法写入剪贴板，请手动选择并复制上方文本。","Clipboard unavailable. Select and copy the text above.");
      } finally {
        copy.disabled = false;
      }
    };
    details.append(summary,preview,status,copy);
    return details;
  }
  window.KagentDeskReview = {panel};
})();
