"use strict";

(() => {
  const tr = (zh, en) => window.KagentLocale.text(zh, en);
  const el = (tag, text) => {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    return node;
  };
  function action(id, zh, en, handler) {
    const button = el("button", tr(zh, en));
    button.id = id;
    button.type = "button";
    button.onclick = handler;
    return button;
  }
  function section(title) {
    const box = el("section");
    box.append(el("h4",title));
    return box;
  }
  function field(list, label, value) {
    const term = el("dd", value);
    term.translate = false;
    list.append(el("dt",label), term);
  }
  const number = index => tr("假设 " + (index + 1), "Hypothesis " + (index + 1));
  const kinds = {experiment:["实验实测","Measured result"],literature:["文献节选","Literature excerpt"],observation:["用户观测","Reported observation"]};
  function explanationCard(item, index) {
    const card = el("div");
    card.className = "hypothesis-explanation";
    card.append(el("h4",number(index)), el("p",item.explanation), el("strong",tr("可检验预测","Testable prediction")), el("p",item.prediction));
    const details = el("details");
    details.append(el("summary",tr("依据","Evidence") + " · " + item.evidence.length));
    for (const source of item.evidence) {
      const kind = kinds[source.kind];
      const entry = el("div");
      entry.className = "hypothesis-reference";
      entry.append(el("strong",(kind ? tr(...kind) + " · " : "") + source.label),
        el("blockquote",source.quote), el("small",source.reference));
      details.append(entry);
    }
    card.append(details);
    return card;
  }
  function verified(run) {
    return run?.receipt?.status === "succeeded" && /^[a-f0-9]{64}$/.test(run.receipt.input_sha256) &&
      /^[a-f0-9]{64}$/.test(run.receipt.script_sha256) && run.receipt.script_sha256 === run.recipe?.script_sha256;
  }
  function sameScriptAndInput(run, selected) {
    return ["name","host","root","script","script_sha256"].every(key => run.recipe[key] === selected.recipe[key]) &&
      run.input === selected.input && run.recipe.inputs[run.input] === selected.recipe.inputs[selected.input];
  }
  function sameParameters(left,right) {
    return Object.keys(left).length === Object.keys(right).length && Object.entries(left).every(([key,value]) => right[key] === value);
  }
  function readout(plan, run, runs) {
    const {selected} = plan, {receipt} = run;
    if (!receipt || receipt.status === "running") return tr("等待实验回执。", "Awaiting the experiment result.");
    const unavailable = tr("无法判别。","Cannot distinguish these predictions. ");
    if (receipt.status !== "succeeded") return unavailable + (receipt.error || tr("实验未成功完成。","The experiment did not complete successfully."));
    if (!verified(run) || !sameScriptAndInput(run,selected) || !sameParameters(run.params,selected.params) ||
        run.timeout_seconds !== selected.timeout_seconds || (run.baseline_id ?? null) !== selected.baseline_id) {
      return unavailable + tr("运行设置、脚本或输入未经核实。","The run settings, script or input could not be verified.");
    }
    if (selected.baseline_id) {
      const baseline = runs.find(item => item.run_id === selected.baseline_id);
      if (!verified(baseline) || !sameScriptAndInput(baseline,selected) || run.expected_input_sha256 !== baseline.receipt.input_sha256 ||
          receipt.input_sha256 !== baseline.receipt.input_sha256) {
        return unavailable + tr("运行和基线的脚本、输入或绑定记录不一致。","The recorded baseline, script or input does not match this run.");
      }
    }
    const value = receipt.metrics?.[selected.metric];
    if (!Number.isFinite(value)) return unavailable + tr("本次回执缺少实测指标 ","The receipt has no measured value for ") + selected.metric;
    const ranges = selected.ranges;
    if (!Array.isArray(ranges) || ranges.length !== 2 || !ranges.every(r => r && (r.min === null || Number.isFinite(r.min)) &&
      (r.max === null || Number.isFinite(r.max)) && (r.min === null || r.max === null || r.min <= r.max))) {
      return unavailable + tr("方案缺少可核对的预测区间。","The plan has no verifiable prediction intervals.");
    }
    const matched = ranges.map((r,i) => (r.min === null || r.min <= value) && (r.max === null || value <= r.max) ? number(i) : null).filter(Boolean);
    return selected.metric + " = " + value + " · " + (matched.length
      ? tr("本次观测与" + matched.join("、") + " 的预测相符。两种机制仍可能并存。",
        "This observation is consistent with the prediction of " + matched.join(" and ") + ". Both mechanisms may still coexist.")
      : tr("两项预测均未匹配。","Neither prediction matched."));
  }
  function selectedExperiment(plan, runs, handlers) {
    const selected = plan.selected, recipe = selected.recipe;
    const box = section(tr("建议的区分实验","Suggested discriminating experiment"));
    box.append(el("strong",recipe.name), el("p",selected.reason));
    const data = el("dl");
    field(data,tr("脚本","Script"),recipe.host + " · " + recipe.root + "/" + recipe.script);
    field(data,tr("输入","Input"),selected.input + " · " + recipe.inputs[selected.input]);
    for (const [key,value] of Object.entries(selected.params)) field(data,key,value);
    field(data,tr("运行时限","Time limit"),selected.timeout_seconds + tr(" 秒"," s"));
    field(data,tr("指标","Metric"),selected.metric);
    for (const [i,expectation] of selected.expectations.entries()) field(data,number(i),expectation);
    if (selected.baseline_id) field(data,tr("绑定基线","Bound baseline"),selected.baseline_id);
    box.append(data);
    const run = runs.find(item => item.run_id === plan.plan_id);
    if (!run) {
      box.append(action("hypothesis-start","确认并运行此实验","Confirm and run this experiment",handlers.start));
      return box;
    }
    const interpretation = el("p",readout(plan,run,runs));
    interpretation.id = "hypothesis-interpretation";
    box.append(el("strong",tr("实测结果","Measured result")), interpretation);
    if (!run.receipt || run.receipt.status === "running") box.append(action("hypothesis-refresh","刷新运行结果","Refresh result",handlers.refresh));
    box.append(action("hypothesis-view-run","查看本次运行","View this run",handlers.showRun));
    return box;
  }
  function render(container, plan, runs, handlers) {
    container.replaceChildren();
    const title = el("h3",plan.phenomenon);
    title.className = "hypothesis-observation";
    container.append(title);
    if (plan.explanations.length) {
      const group = el("div");
      group.className = "hypothesis-explanations";
      group.append(...plan.explanations.map(explanationCard));
      container.append(group);
    }
    if (plan.selected) container.append(selectedExperiment(plan,runs,handlers));
    if (plan.alternatives?.length) {
      const details = el("details");
      details.append(el("summary",tr("对比已登记实验","Compare registered experiments")));
      const list = el("ol");
      for (const option of plan.alternatives) {
        const row = el("li");
        row.append(el("strong",option.name), el("p",(option.eligible ? tr("可区分","Eligible") : tr("不适用","Ineligible")) +
          " · " + tr("登记时限 ","Registered time limit ") + option.max_seconds + tr(" 秒"," s")), el("p",option.reason));
        list.append(row);
      }
      details.append(list);
      container.append(details);
    }
    if (plan.missing.length) {
      const box = section(tr("还需观测","Observations needed"));
      const list = el("ol");
      list.append(...plan.missing.map(item => el("li",item)));
      box.append(list);
      container.append(box);
    }
  }
  window.KagentHypothesisResult = {render,verified};
})();
