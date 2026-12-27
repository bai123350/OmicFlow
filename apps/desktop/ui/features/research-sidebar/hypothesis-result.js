"use strict";

(() => {
  const tr = (zh, en) => window.KagentLocale.text(zh, en);
  const el = (tag, text) => {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    return node;
  };
  function literal(tag, text) {
    const node = el(tag,text);
    node.translate = false;
    return node;
  }
  function action(id, zh, en, handler) {
    const button = el("button", tr(zh, en));
    button.id = id;
    button.type = "button";
    button.onclick = handler;
    return button;
  }
  function field(list, label, value) {
    list.append(el("dt",label), literal("dd",value));
  }
  const number = index => tr("假设 " + (index + 1), "Hypothesis " + (index + 1));
  const kinds = {experiment:["实验实测","Measured result"],literature:["文献节选","Literature excerpt"],observation:["用户观测","Reported observation"]};
  function explanationCard(item, index, expectation) {
    const card = el("div");
    card.className = "hypothesis-explanation";
    const heading = el("div");
    heading.className = "hypothesis-claim";
    heading.append(el("h4",number(index)), literal("p",item.explanation));
    const prediction = el("div");
    prediction.className = "hypothesis-prediction";
    prediction.append(el("strong",tr("可检验预测","Testable prediction")), literal("p",item.prediction));
    if (expectation) prediction.append(literal("code",expectation));
    const details = el("details");
    details.className = "hypothesis-evidence";
    details.append(el("summary",tr("依据","Evidence") + " · " + item.evidence.length));
    for (const source of item.evidence) {
      const kind = kinds[source.kind];
      const entry = el("div");
      entry.className = "hypothesis-reference";
      entry.append(literal("strong",(kind ? tr(...kind) + " · " : "") + source.label),
        literal("blockquote",source.quote), literal("small",source.reference));
      details.append(entry);
    }
    card.append(heading,prediction,details);
    return card;
  }
  function verified(run) {
    return run?.receipt?.status === "succeeded" && /^[a-f0-9]{64}$/.test(run.receipt.input_sha256) &&
      /^[a-f0-9]{64}$/.test(run.receipt.script_sha256) && run.receipt.script_sha256 === run.recipe?.script_sha256;
  }
  // A view can load many run IDs for a picker without showing their scores.
  // Notify only for the rows this render actually exposes, scoped to this chat.
  function disclose({projectPath,sessionId},ids,container) {
    const unique=[...new Set(ids.filter(Boolean))];
    for(let i=0;i<unique.length;i+=128){
      const shownIds=unique.slice(i,i+128);
      window.KagentNavigation.invoke("registered_experiment_runs",{projectPath,sessionId,showScores:true,shownIds})
        .catch(()=>{
          if(container.isConnected&&!container.querySelector(".score-history-warning")){
            const warning=el("p",tr("未能记录本次得分披露，请人工复核验证集使用史。",
              "Score disclosure was not recorded. Verify prior use manually."));
            warning.className="score-history-warning";
            container.append(warning);
          }
        });
    }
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
    if (!receipt || receipt.status === "running") return {state:"pending",message:tr("等待实验回执。", "Awaiting the experiment result.")};
    const unavailable = tr("无法判别。","Cannot distinguish these predictions. ");
    const unknown = message => ({state:"unavailable",message:unavailable + message});
    if (receipt.status !== "succeeded") return unknown(receipt.error || tr("实验未成功完成。","The experiment did not complete successfully."));
    if (!verified(run) || !sameScriptAndInput(run,selected) || !sameParameters(run.params,selected.params) ||
        run.timeout_seconds !== selected.timeout_seconds || (run.baseline_id ?? null) !== selected.baseline_id) {
      return unknown(tr("运行设置、脚本或输入未经核实。","The run settings, script or input could not be verified."));
    }
    if (selected.baseline_id) {
      const baseline = runs.find(item => item.run_id === selected.baseline_id);
      if (!verified(baseline) || !sameScriptAndInput(baseline,selected) || run.expected_input_sha256 !== baseline.receipt.input_sha256 ||
          receipt.input_sha256 !== baseline.receipt.input_sha256) {
        return unknown(tr("运行和基线的脚本、输入或绑定记录不一致。","The recorded baseline, script or input does not match this run."));
      }
    }
    const value = receipt.metrics?.[selected.metric];
    if (!Number.isFinite(value)) return unknown(tr("本次回执缺少实测指标 ","The receipt has no measured value for ") + selected.metric);
    const ranges = selected.ranges;
    if (!Array.isArray(ranges) || ranges.length !== 2 || !ranges.every(r => r && (r.min === null || Number.isFinite(r.min)) &&
      (r.max === null || Number.isFinite(r.max)) && (r.min === null || r.max === null || r.min <= r.max))) {
      return unknown(tr("方案缺少可核对的预测区间。","The plan has no verifiable prediction intervals."));
    }
    const matched = ranges.map((r,i) => (r.min === null || r.min <= value) && (r.max === null || value <= r.max) ? number(i) : null).filter(Boolean);
    return {state:matched.length ? "matched" : "unmatched", measured:selected.metric + " = " + value, message:matched.length
      ? tr("本次观测与" + matched.join("、") + " 的预测相符。两种机制仍可能并存。",
        "This observation is consistent with the prediction of " + matched.join(" and ") + ". Both mechanisms may still coexist.")
      : tr("两项预测均未匹配。请复核测量质量和单位，保留原预测并考虑其他解释。","Neither prediction matched. Check quality and units, retain both predictions and consider another explanation.")};
  }
  function readingSummary(reading) {
    if (!reading) return tr("未登记读数精度","Reading precision not recorded");
    const labels = {
      unknown:["精度未知，需人工核对","Unknown precision, review manually"],
      distinct:["舍入后仍可区分","Distinct after rounding"],
      overlap:["舍入后读数可能重叠","Readings may overlap after rounding"],
      unreliable:["超出可靠的步长比较范围","Outside the reliable comparison range"],
    };
    const label = tr(...(labels[reading.resolution] || labels.unknown));
    return (reading.step ? tr("步长 ","Step ") + reading.step + " · " : "") + label +
      (reading.over_budget ? tr(" · 超过时限上限"," · Over the time cap") : "");
  }
  function selectedExperiment(plan, runs, handlers) {
    const selected = plan.selected, recipe = selected.recipe;
    const box = el("section");
    box.className = "hypothesis-recommendation";
    const recipeName = literal("strong",recipe.name);
    recipeName.className = "hypothesis-recipe-name";
    const heading = el("div");
    heading.className = "hypothesis-recipe-heading";
    heading.append(el("h4",tr("建议的区分实验","Suggested discriminating experiment")),recipeName);
    box.append(heading,literal("p",selected.reason));
    const data = el("dl");
    data.className = "hypothesis-settings";
    field(data,tr("脚本","Script"),recipe.host + " · " + recipe.root + "/" + recipe.script);
    field(data,tr("输入","Input"),selected.input + " · " + recipe.inputs[selected.input]);
    for (const [key,value] of Object.entries(selected.params)) field(data,key,value);
    field(data,tr("运行时限","Time limit"),selected.timeout_seconds + tr(" 秒"," s"));
    field(data,tr("指标","Metric"),selected.metric);
    const option = plan.alternatives?.find(item => item.name === selected.recipe.name);
    field(data,tr("读数检查","Reading check"),readingSummary(option?.reading));
    if (selected.baseline_id) field(data,tr("绑定基线","Bound baseline"),selected.baseline_id);
    box.append(data);
    const controls = el("div");
    controls.className = "hypothesis-result-actions";
    const run = runs.find(item => item.run_id === plan.plan_id);
    if (!run) {
      const start = action("hypothesis-start","确认并运行此实验","Confirm and run this experiment",handlers.start);
      start.className = "hypothesis-primary";
      controls.append(start);
    } else {
      const outcome = readout(plan,run,runs);
      const reading = el("div");
      reading.className = "hypothesis-reading";
      reading.dataset.state = outcome.state;
      const interpretation = el("div");
      interpretation.id = "hypothesis-interpretation";
      if (outcome.measured) {
        interpretation.append(literal("strong",outcome.measured));
        disclose({projectPath:run.project,sessionId:run.session_id},[run.run_id],reading);
      }
      interpretation.append(el("p",outcome.message));
      reading.append(el("h4",tr("实测结果","Measured result")), interpretation);
      box.append(reading);
      if (!run.receipt || run.receipt.status === "running") controls.append(action("hypothesis-refresh","刷新运行结果","Refresh result",handlers.refresh));
      controls.append(action("hypothesis-view-run","查看本次运行","View this run",handlers.showRun));
    }
    box.append(controls);
    return box;
  }
  function render(container, plan, runs, handlers) {
    container.replaceChildren();
    const title = literal("h3",plan.phenomenon);
    title.className = "hypothesis-observation";
    title.tabIndex = -1;
    container.append(title);
    if (plan.explanations.length) {
      const group = el("div");
      group.className = "hypothesis-explanations";
      group.append(...plan.explanations.map((item,i) => explanationCard(item,i,plan.selected?.expectations?.[i])));
      container.append(group);
    }
    if (plan.literature) {
      const roles = {
        counterexample:["同条件反例线索","Counterexample under matching conditions"],
        possible_counterexample:["反例线索，条件待核","Possible counterexample, check conditions"],
        original:["原结论依据","Original evidence"],
        incomparable:["条件不可比，不用于论证","Different conditions, excluded from argument"],
        background:["近期背景，未判定方向","Background, direction unassessed"],
      };
      const details = el("details");
      details.className = "hypothesis-alternatives";
      const found = plan.literature.some(source => ["counterexample","possible_counterexample"].includes(source.role));
      details.append(el("summary",found
        ? tr("发现反例线索，查看文献取舍","Counterevidence found · review sources")
        : tr("本次范围内未找到反例线索，查看文献取舍","No counterevidence found in this scope · review sources")));
      details.append(el("p",tr("只沿用同句结论的既有核对和补查标注，请复核原文与适用条件。","Labels require the same recorded claim. Review passages and conditions.")));
      for (const source of plan.literature) {
        const row = el("div");
        row.className = "hypothesis-reference";
        row.append(el("strong",tr(...(roles[source.role] || roles.background))),literal("p",source.label),
          literal("blockquote",source.quote),literal("small",source.reference));
        details.append(row);
      }
      container.append(details);
    }
    if (plan.selected) container.append(selectedExperiment(plan,runs,handlers));
    if (plan.alternatives?.length) {
      const details = el("details");
      details.className = "hypothesis-alternatives";
      details.append(el("summary",tr("对比已登记实验","Compare registered experiments")));
      if (plan.limits?.max_seconds) details.append(el("p",tr("时限上限 ","Time cap ") + plan.limits.max_seconds + tr(" 秒"," s")));
      if (plan.limits?.instrument) details.append(literal("p",plan.limits.instrument.metric + tr(" · 步长 "," · Step ") + plan.limits.instrument.step));
      details.append(el("p",tr("先检查时限和读数能否区分预测，再比较登记时限。读数检查不评估统计功效。","Screen by time cap and reading precision, then rank by time limit. This does not assess statistical power.")));
      const list = el("ol");
      for (const option of plan.alternatives) {
        const row = el("li");
        row.append(literal("strong",option.name), el("p",(option.eligible ? tr("可选","Eligible") : tr("不适用","Ineligible")) +
          " · " + tr("登记时限 ","Registered time limit ") + option.max_seconds + tr(" 秒"," s")), literal("p",option.reason));
        if (option.reading) row.append(literal("p",option.reading.predictions.join(" / ")),el("strong",readingSummary(option.reading)));
        list.append(row);
      }
      details.append(list);
      container.append(details);
    }
    if (plan.missing.length) {
      const box = el("section");
      box.className = "hypothesis-missing";
      const list = el("ol");
      list.append(...plan.missing.map(item => literal("li",item)));
      box.append(el("h4",tr("还需观测","Observations needed")),list);
      container.append(box);
    }
  }
  window.KagentHypothesisResult = {render,verified,disclose};
})();
