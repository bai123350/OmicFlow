module.exports = async function checkWorkflowSkill() {
  const check = (ok, why) => { if (!ok) throw Error(why); };
  const wait = async (fn, why) => {
    for (let i = 0; i < 120; i++) {
      if (fn()) return;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(why);
  };
  const panel = document.getElementById("workflow-skill");
  const project = {name:"技能草稿",path:"C:\\Research\\Skill"};
  const invoke = window.__TAURI__.core.invoke;
  const requests = [];
  window.__TAURI__.core.invoke = async (name, args) => {
    if (name !== "workflow_skill") return invoke(name, args);
    check(args.sessionId === 1 && args.projectPath === project.path, "skill operation lost project scope");
    const r = args.request;
    requests.push(r);
    if (r.op === "list") return [{id:7, receipt:"request-7", created:"2026-01-01", title:"复核", steps:2}];
    if (r.op === "open") return {name:"workflow-7",revision:0,dataset:{study:3,training:1,holdout:3,key:"scope"},draft:{
      description:"分析",inputs:"题录",procedure:"检查",failures:"资料缺失"
    }};
    if (r.op === "suggest") {
      check(r.dataset==="scope","training scope");
      return {draft:{...r.draft,failures:"核对原始页码"},applied:[{label:"补充页码",revision:1}]};
    }
    if (r.op === "preview") {
      check(r.dataset==="scope"&&r.draft.failures==="核对原始页码","suggestion and dataset");
      const pass={pass:true},fail={pass:false,missing:true};
      return {revision:r.revision + 1, markdown:"<b>方法</b> " + r.draft.inputs, digest:"digest-" + (r.revision + 1),
        comparison:{parent:"old",baseline_markdown:"资料缺失",baseline_digest:"base",report:{dataset:{key:"scope"},baseline_revision:0,
          before:1,after:2,regressions:1,changed:["failures"],checks:[
            {label:"页码",hash:"A",role:"support",before:fail,after:pass,revision:1},
            {label:"范围",hash:"B",role:"condition",before:fail,after:pass,revision:1},
            {label:"<b>反向结果</b>",hash:"C",role:"counter",before:pass,after:fail,regression:true,revision:2,require:"保留反证",source:14,historical_replay:null}
          ]}}};
    }
    if (r.op === "answers") {
      const s=r.submission;
      check(s.dataset==="scope"&&s.confirmed&&s.baseline_digest==="base"&&r.digest==="digest-2"&&s.pairs.length===1&&s.pairs[0].hash==="C"&&s.pairs[0].revision===2,"answer binding");
      return {hash:"observation",report:{baseline_run:s.baseline_run,candidate_run:s.candidate_run,count:1,total:3,
        before:1,after:0,regressions:1,checks:[{hash:"C",before:{pass:true},after:{pass:false,missing:true},regression:true}]}};
    }
    if (r.op === "approve") return {name:"workflow-7"};
    throw Error("unknown skill action");
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await wait(() => window.KagentChat.sessionId === 1, "active session");
    window.KagentSettings.open("workflows");
    panel.open = true;
    const picker = panel.querySelector("select");
    await wait(() => picker.options.length === 2, "workflow receipts");
    picker.value = "7";
    picker.dispatchEvent(new Event("change"));
    await wait(() => panel.querySelector("textarea"), "draft opens");
    check(!panel.querySelector("input") && requests.length === 2, "draft cannot self-approve");
    const save = panel.querySelector("button");
    panel.querySelectorAll("button")[1].click();
    await wait(()=>panel.querySelector('[name="failures"]').value==="核对原始页码","editable candidate");
    check(!panel.querySelector("input"),"suggest cannot approve");
    save.click();
    await wait(() => panel.querySelector("section"), "preview");
    check(panel.textContent.includes("1 → 2 / 3")&&panel.textContent.includes("退步 · 反证")&&!panel.querySelector("section b"),"lost counterevidence");
    check(panel.textContent.includes("未运行模型")&&panel.textContent.includes("轨迹不全，无法判断"),"unexecuted vs. unknown");
    const approve = () => panel.querySelector('button[name="approve"]');
    const agree = () => panel.querySelector('input[name="approve"]');
    check(approve().disabled && !panel.querySelector("pre b"), "require consent and render untrusted preview as text");
    agree().click();
    const inputs = panel.querySelector('[name="inputs"]');
    inputs.value = "完整论文";
    inputs.dispatchEvent(new Event("input"));
    check(!panel.querySelector("pre") && !panel.querySelector("input"), "editing invalidates preview and consent");
    save.click();
    await wait(() => [...panel.querySelectorAll("pre")].some(p=>p.textContent.includes("完整论文")), "revised preview");
    check(approve().disabled, "approval must be renewed");
    check(panel.textContent.includes("实际回答对照 · 未评测"),"no default answer score");
    agree().click();
    const fill = (name,value,index=0)=>{
      const field=panel.querySelectorAll('[name="'+name+'"]')[index];
      field.value=value;
      field.dispatchEvent(new Event("input",{bubbles:true}));
    };
    fill("baseline_run","old");fill("candidate_run","new");fill("baseline","保留反证",2);fill("candidate","没有说明",2);
    check(approve().disabled&&agree().disabled,"answer input locks approval");
    panel.querySelector('[name="confirmed"]').click();
    panel.querySelector('[name="answers"]').click();
    await wait(()=>panel.textContent.includes("回答满足要求 1 → 0 / 1"),"observed results");
    check(approve().disabled&&!agree().checked&&panel.textContent.includes("未评测 2"),"must review actual response checks");
    agree().click();
    approve().click();
    await wait(() => panel.textContent.includes("已在当前项目启用"), "approval status");
    const approval = requests.at(-1);
    check(approval.id === 7 && approval.revision === 2 && approval.digest === "digest-2" && approval.answer_hash==="observation" && !approval.draft,
      "only the checked version can be approved");
    document.dispatchEvent(new CustomEvent("kagent:chat-session-changed", {detail:{sessionId:2}}));
    check(!panel.open && !picker.options.length, "changing session forgets the proposal");
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST",body:String(error.stack || error)});
  } finally {
    window.__TAURI__.core.invoke = invoke;
  }
};
