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
    if (r.op === "open") return {name:"workflow-7",revision:0,draft:{
      description:"分析",inputs:"题录",procedure:"检查",failures:"资料缺失"
    }};
    if (r.op === "preview") return {revision:r.revision + 1, markdown:"<b>方法</b> " + r.draft.inputs, digest:"digest-" + (r.revision + 1)};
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
    save.click();
    await wait(() => panel.querySelector("pre"), "preview");
    const approve = () => panel.querySelector("button:last-child");
    check(approve().disabled && !panel.querySelector("pre b"), "require consent and render untrusted preview as text");
    panel.querySelector("input").click();
    const inputs = panel.querySelector('[name="inputs"]');
    inputs.value = "完整论文";
    inputs.dispatchEvent(new Event("input"));
    check(!panel.querySelector("pre") && !panel.querySelector("input"), "editing invalidates preview and consent");
    save.click();
    await wait(() => panel.querySelector("pre")?.textContent.includes("完整论文"), "revised preview");
    check(approve().disabled, "approval must be renewed");
    panel.querySelector("input").click();
    approve().click();
    await wait(() => panel.textContent.includes("已在当前项目启用"), "approval status");
    const approval = requests.at(-1);
    check(approval.id === 7 && approval.revision === 2 && approval.digest === "digest-2" && !approval.draft,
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
