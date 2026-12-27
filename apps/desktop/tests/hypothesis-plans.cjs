module.exports = async function hypothesisPlans() {
  const get = id => document.getElementById(id);
  const $ = id => get("hypothesis-" + id);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const wait = async (fn, message) => {
    for (let i = 0; i < 125; i++) {
      if (fn()) return;
      await new Promise(resolve => setTimeout(resolve,20));
    }
    throw Error(message);
  };
  const choose = (id,value) => { $(id).value = value; $(id).dispatchEvent(new Event("change")); };
  const project = {name:"站点观测",path:"C:\\Research\\Stations"};
  const digest = "a".repeat(64), inputHash = "b".repeat(64);
  const recipe = {name:"站点留出",host:"station",root:"/srv/study",script:"holdout.py",script_sha256:digest,
    parameters:{subset:["all","holdout"]},inputs:{sites:"data/sites.csv"},max_seconds:60};
  const base = {run_id:crypto.randomUUID(),project:project.path,session_id:1,recipe,input:"sites",params:{subset:"all"},timeout_seconds:60,
    receipt:{status:"succeeded",metrics:{gap:6},script_sha256:digest,input_sha256:inputHash}};
  const observation = "沿海站点的留出误差升高。", missingId = crypto.randomUUID(), foreignId = crypto.randomUUID();
  const missing = {plan_id:missingId,project:project.path,session_id:1,phenomenon:"首次读数缺少单位",baseline_id:null,
    explanations:[],alternatives:[],selected:null,missing:["同站参考仪的测量单位"]};
  const foreign = {...missing,plan_id:foreignId,project:"other",phenomenon:"OTHER-SCOPE"};
  const explanations = [
    {explanation:"站点测量偏移",prediction:"校正后偏差会消失",evidence:[{kind:"observation",label:"站点记录",reference:"obs/1",quote:"沿海站点 <img src=x>"}]},
    {explanation:"站点温度分布变化",prediction:"留出站点的偏差仍高",evidence:[{kind:"experiment",label:"基线观测",reference:base.run_id,quote:"gap = 6"}]},
  ];
  const selected = {recipe,input:"sites",params:{subset:"holdout"},baseline_id:base.run_id,metric:"gap",timeout_seconds:60,
    ranges:[{min:null,max:0},{min:4,max:null}],expectations:["gap ≤ 0","gap ≥ 4"],reason:"同一数据只需一次短程留出计算。"};
  const plans = [missing,foreign], runs = [base], generates = [], starts = [];
  let run, activeId, failOnce = true, resumeLate, delay = false, histories = 0;
  const orig = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (cmd,args) => {
    if (cmd === "hypothesis_plan_history") {
      histories++;
      if (delay) { delay = false; return new Promise(resolve => { resumeLate = () => resolve([...plans]); }); }
      return [...plans];
    }
    if (cmd === "registered_experiment_runs") return [...runs];
    if (cmd === "experiment_recipes") return [recipe];
    if (cmd === "generate_hypothesis_plan") {
      generates.push(args);
      if (failOnce) { failOnce = false; throw Error("请先选择已配置的模型"); }
      activeId = args.requestId;
      const plan = {plan_id:activeId,project:project.path,session_id:1,phenomenon:observation,baseline_id:args.baselineId,explanations,
        literature:[{role:"counterexample",reference:"check:abc/1",label:"反向读数",quote:"气温没有上升。"}],
        limits:args.limits,selected,missing:[],alternatives:[
          {name:recipe.name,max_seconds:60,reason:"校正后误差可区分预测",eligible:true,
            reading:{resolution:"distinct",step:0.1,metric:"gap",predictions:selected.expectations}},
          {name:"短时实验",max_seconds:30,reason:"边界过近",eligible:false,
            reading:{resolution:"overlap",step:0.1,metric:"gap",predictions:["gap ≤ 1","gap ≥ 1.02"]}},
        ]};
      plans.unshift(plan);
      return plan;
    }
    if (cmd === "start_hypothesis_experiment") {
      starts.push(args);
      if (starts.length === 1) throw Error("reply lost");
      run = {...base,run_id:args.planId,params:selected.params,baseline_id:base.run_id,expected_input_sha256:inputHash,receipt:{status:"running",metrics:{}}};
      runs.unshift(run);
      return run;
    }
    if (cmd === "refresh_registered_experiment") {
      check(args.requestId === activeId && args.sessionId === 1 && args.projectPath === project.path,"refresh keeps the bound run");
      run.receipt = {...base.receipt,metrics:{gap:0}};
      return run;
    }
    return orig(cmd,args);
  };
  async function reopen() {
    get("open-hypothesis-plans").click();
    await wait(() => $("plans").open && !$("form").querySelector("fieldset").disabled,"scoped plan history loaded");
  }
  const result = () => $("result").innerText;
  try {
    window.turns.push({user:"提出竞争假设：首次读数缺少单位",mode:"hypothesis_plan",action:"research",request_id:missingId,
      answer:"请补充同站参考仪的测量单位。",source_urls:[]});
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await wait(() => window.KagentChat.sessionId === 1 && document.querySelector(".hypothesis-open"),"loaded linked chat reply");
    if (get("workspace-tools").hidden) get("app-tools-toggle").click();
    get("tools-tab-research").click();
    await reopen();
    check($("history").checkVisibility() && document.activeElement === $("observation"),
      "chats with saved plans show the history selector and focus the observation for a new plan");
    check(![...$("history").options].some(item => item.value === foreignId) && $("baseline").length === 2,"history and verified baseline are scoped");
    choose("history",missingId);
    check(result().includes("同站参考仪的测量单位") && !$("start") && !result().includes("假设 1"),"observations needed, no invented predictions or launch");
    choose("history","");
    $("generate").click();
    check($("observation").validity.valueMissing && document.activeElement === $("observation") && !generates.length,
      "native required-field validation keeps an empty observation in the form without submitting");
    $("observation").value = observation;
    $("baseline").focus();
    check(!$("baseline").disabled && document.activeElement === $("baseline"),"a verified baseline is keyboard reachable");
    choose("baseline",base.run_id);
    $("limits").open = true;
    choose("metric","gap");
    $("step").value = "0";
    $("generate").click();
    check(!generates.length && $("status").textContent.includes("步长"),"invalid resolution blocked locally");
    $("step").value = "0.10";
    $("seconds").value = "60";
    $("generate").click();
    await wait(() => $("status").innerText.includes("选择已配置的模型"),"model selection error can be retried");
    $("generate").click();
    await wait(() => $("start") && !$("start").disabled,"generated plan is ready for confirmation");
    const {instrument,max_seconds} = generates[1].limits;
    check(instrument.metric === "gap" && instrument.step === 0.1 && max_seconds === 60,"local instrument scale and time cap reach the bound request");
    check(result().includes("舍入后仍可区分") && $("result").textContent.includes("舍入后读数可能重叠"),
      "the selected and rejected options retain their precision checks");
    check(generates.length === 2 && generates[0].requestId === generates[1].requestId && generates[1].baselineId === base.run_id &&
      !starts.length && generates[1].sessionId === 1 && generates[1].projectPath === project.path,"generating a plan never runs code and binds the requested baseline");
    const cards = [...$("result").querySelectorAll(".hypothesis-explanation")];
    check(cards.length === 2 && result().includes("gap ≥ 4") && result().includes("60 秒") && result().includes("holdout.py"),"two predictions plus actual execution settings");
    cards.forEach(card => card.querySelector("summary").click());
    check(result().includes("<img src=x>") && !$("result").querySelector("img") && result().includes("gap = 6"),"only quoted evidence is rendered as literal text");
    for (const theme of ["dark","light"]) {
      window.dispatchEvent(new CustomEvent("kagent:theme",{detail:theme}));
      const content = $("plans").querySelector(".hypothesis-content");
      check(content.scrollWidth <= content.clientWidth + 1 && $("plans").getBoundingClientRect().right <= innerWidth,"readable dialog fits narrow light and dark layouts");
    }
    check(result().includes("发现反例线索") && $("result").textContent.includes("check:abc/1"),"counterexample and selection source shown before confirmation");
    $("start").click();
    await wait(() => $("status").innerText.includes("reply lost"),"uncertain launch can be recovered");
    $("start").click();
    await wait(() => $("refresh") && !$("refresh").disabled,"same pending run can be refreshed");
    check(starts.length === 2 && starts.every(args => args.planId === activeId && args.projectPath === project.path && args.sessionId === 1) &&
      Object.keys(starts[0]).length === 3,"confirmation only submits the saved scoped plan ID");
    $("refresh").click();
    await wait(() => $("interpretation").textContent.includes("gap = 0"),"zero-valued result is displayed");
    check($("interpretation").textContent.includes("假设 1 的预测相符"),"closed endpoint matches the predicted interval");
    $("view-run").click();
    await wait(() => get("registered-experiments").open && document.activeElement?.dataset.runId === activeId,"open the exact registered run");
    get("experiment-close").click();
    for (const [receipt,expected] of [
      [{metrics:{gap:4}},"假设 2 的预测相符"],[{metrics:{gap:2}},"复核测量质量和单位"],[{metrics:{other:7}},"缺少实测指标"],
      [{input_sha256:"c".repeat(64)},"基线"],[{script_sha256:"f".repeat(64)},"无法判别"],[{status:"failed",error:"CSV missing"},"CSV missing"],
    ]) {
      run.receipt = {...base.receipt,...receipt};
      await reopen();
      choose("history",activeId);
      check($("interpretation").textContent.includes(expected),"scoped readout for " + expected);
      $("close").click();
    }
    document.querySelector(".hypothesis-open").click();
    await wait(() => $("plans").open && !$("history").disabled,"linked history opened");
    check($("history").value === missingId && result().includes("同站参考仪") && !$("start"),"chat links open their original plan, even after a newer plan exists");
    $("close").click();
    delay = true;
    get("open-hypothesis-plans").click();
    await wait(() => resumeLate,"late history held");
    await window.KagentChat.selectSession(null,1);
    resumeLate();
    await wait(() => !$("plans").open,"switching chat closes scoped plan");
    await reopen();
    check(!$("history").checkVisibility() && $("history").length === 1 && $("baseline").length === 1 && $("baseline").disabled &&
      $("baseline").options[0].textContent.includes("无可用") && !$("result").textContent && histories > 2,
      "neither late history nor a foreign plan or run is visible in the next chat");
    check(document.activeElement === $("observation"),"a fresh chat opens directly in the observation field");
    // A user-resized textarea creates a long form even at a tall window size.
    $("observation").style.height = "1000px";
    $("observation").style.maxHeight = "none";
    let scroller = $("observation").parentElement;
    while (scroller && !(scroller.scrollHeight > scroller.clientHeight + 10 && /auto|scroll/.test(getComputedStyle(scroller).overflowY))) {
      scroller = scroller.parentElement;
    }
    check(scroller && $("plans").contains(scroller),"the modal owns the scrollable form body");
    const bounds = $("plans").getBoundingClientRect();
    const buttonTop = $("generate").getBoundingClientRect().top;
    scroller.scrollTop = scroller.scrollHeight;
    const submit = $("generate").getBoundingClientRect();
    const disclosure = document.getElementById($("generate").getAttribute("aria-describedby")).getBoundingClientRect();
    check(scroller.scrollTop > 0 && Math.abs(submit.top - buttonTop) < 2 &&
      [submit,disclosure].every(rect => rect.height > 0 && rect.top >= bounds.top && rect.bottom <= bounds.bottom),
      "the action and its model-input disclosure remain visible as the form body scrolls");
    $("close").click();
    delay = true;
    resumeLate = null;
    get("open-hypothesis-plans").click();
    await wait(() => resumeLate,"a new plan opened with a delayed history read");
    $("close").focus();
    resumeLate();
    await wait(() => !$("form").querySelector("fieldset").disabled,"the delayed read completed");
    check(document.activeElement === $("close"),"late loading preserves the user's chosen keyboard focus");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report",{method:"POST",body:String(error.stack || error)});
  }
};
