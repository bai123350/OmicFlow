module.exports = async function checkWorkflowCatalogue() {
  const get = id => document.getElementById(`wf-${id}`);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  const waitFor = async (condition, message) => {
    for (let attempt = 0; attempt < 120; attempt++) {
      const result = condition();
      if (result) return result;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  };
  let presets;
  const synthesisId = "literature-evidence-synthesis";
  const review = "research-design-roundtable";
  const saves = [];
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (name, args) => {
    if (name === "list_workflow_templates") return structuredClone([...presets, ...saves.map(({template}) => template)]);
    if (name === "list_specialists") return [
      {id:"methods-reviewer",name:"研究方法审读",builtin:true},
      {id:"research-editor",name:"科研写作编辑",builtin:true},
    ];
    if (name === "save_workflow_template") {
      const data = structuredClone(args);
      saves.push(data);
      return data.template;
    }
    return invoke(name, args);
  };

  try {
    const bundled = await fetch("/fixtures/workflow-templates").then(response => response.json());
    presets = bundled.map(preset => ({...preset, steps:preset.steps.map(step => ({depends_on:[],specialist_id:null,...step}))}));
    await projectDocument();
    window.KagentNavigation.openWorkspace({name:"工作流示例项目",path:"C:\\Research\\Workflow Study"});
    await waitFor(() => window.KagentChat.sessionId === 1, "an active research conversation opens");
    await window.KagentModels.configure({provider:"deepseek",model:"deepseek-chat"});
    const row = id => get("library").querySelector(`[data-workflow-id="${id}"]`);
    const node = id => get("graph").querySelector(`[data-step-id="${id}"]`);
    const chosen = () => get("library").querySelector('button[aria-current="true"]');
    const visibleText = element => element?.getClientRects().length ? element.textContent.trim() : "";
    window.KagentSettings.open("workflows");
    await waitFor(chosen, "the workflow chooser loads the shipped catalogue");
    const advanced = [synthesisId,review,"computational-method-comparison","experiment-reproducibility-review"];
    const legacy = ["evidence-review","methods-review"];
    check(chosen().dataset.workflowId === synthesisId && [...advanced, ...legacy].every(id => row(id)),
      "the new evidence synthesis is selected by default, with all advanced and legacy presets reachable");
    for (const preset of presets) {
      const entry = row(preset.id);
      check(visibleText(entry?.querySelector(".wf-list-count")) === `${preset.steps.length} 步` &&
        visibleText(entry?.querySelector(".wf-list-purpose")) === preset.description,
        `the list shows purpose and step count for ${preset.id}`);
    }
    const synthesis = presets.find(preset => preset.id === synthesisId);
    check(visibleText(get("overview-title")) === synthesis.title && visibleText(get("overview-purpose")) === synthesis.description &&
      visibleText(get("overview-count")) === "6 步 · 4 个阶段" &&
      get("step").disabled && !get("step").checkVisibility() && get("step-preview").checkVisibility() && get("save").hidden,
      "the selected built-in exposes its full purpose, six steps and four stages as a read-only overview");
    check(node("supporting-evidence").parentElement === node("contrary-evidence").parentElement &&
      node("evidence-matrix").textContent.includes(node("contrary-evidence").textContent.split("依赖")[0].trim()),
      "the staged graph shows parallel evidence extraction and its downstream merge");
    const contrary = node("contrary-evidence");
    contrary.focus();
    contrary.click();
    const selectedStep = synthesis.steps.find(step => step.id === "contrary-evidence");
    check(visibleText(get("preview-instructions")) === selectedStep.instructions && visibleText(get("preview-title")) === selectedStep.title &&
      get("preview-expert").textContent === get("specialist").selectedOptions[0].textContent &&
      selectedStep.depends_on.every(id => get("preview-deps").textContent.includes(synthesis.steps.find(step => step.id === id).title)) &&
      contrary.getAttribute("aria-pressed") === "true" && document.activeElement === contrary,
      "the selected built-in step keeps keyboard focus and shows its complete instructions, specialist and prerequisites as text");
    check(get("graph").scrollWidth <= get("graph").clientWidth + 1 &&
      [...get("graph").querySelectorAll("[data-step-id]")].every(button => button.getBoundingClientRect().right <= get("graph").getBoundingClientRect().right + 1),
      "every stage remains readable without horizontal scrolling");
    get("use").click();
    const chip = document.getElementById("chat-assistant-chip");
    await waitFor(() => !document.getElementById("workspace-settings").open && chip.textContent.includes(synthesis.title),
      "Use attaches the selected built-in to the conversation");
    check(!window.chatRequests.length && !saves.length, "using a built-in leaves the draft editable and sends nothing automatically");
    const input = document.getElementById("chat-question");
    const material = "使用我提供的公开资料核对主张。";
    input.value = material;
    input.dispatchEvent(new Event("input", {bubbles:true}));
    document.getElementById("chat-form").requestSubmit();
    const request = await waitFor(() => window.chatRequests[0], "the user can send the workflow normally");
    check(request.workflowId === synthesisId && request.question === material,
      "chat receives the built-in workflow's exact ID and user material");
    const step = {
      id:7, source:"model", state:"running", label:"分析文本 · fixture", output:"", started_ms:12,
      dispatch:{
        workflow:{id:synthesisId, title:"核查分歧与局限", step_id:"contrary-evidence",
          predecessor_outputs:[{step_id:"scope", answer:"<b>仅传递这段文字</b>", excerpted:true}]},
        specialist:{id:"methods-reviewer",name:"研究方法审读"}, instructions:"核对事实与解释",
      },
    };
    window.emitAgentTrace({request_id:request.requestId, elapsed_ms:20, steps:[step]});
    const live = await waitFor(() => document.querySelector(".agent-run-progress .agent-dispatch"), "workflow dispatch before the answer");
    check(visibleText(live).includes("工作流编排器 → 研究方法审读") && live.textContent.includes("核对事实与解释") &&
      live.textContent.includes("scope") && live.textContent.includes("节选") && live.textContent.includes("<b>仅传递这段文字</b>") &&
      !live.querySelector("b"), "the live receipt separates a real excerpt from the task and renders untrusted text literally");
    const completed = {...step, state:"succeeded", finished_ms:312, output:"共 7 个字符",
      dispatch:{...step.dispatch, reply:"<img>保留这项分歧"}};
    request.complete({user:request.question,answer:"完成资料核对",mode:"model",action:"research",evidence:[],
      execution_trace:{elapsed_ms:315,steps:[completed]}});
    await waitFor(() => document.getElementById("chat-log").textContent.includes("完成资料核对"), "the workflow reply is displayed");
    const receipt = document.querySelector(".agent-run-receipt .agent-trace-step");
    receipt.open = true;
    check(visibleText(receipt).includes("研究方法审读 → 工作流编排器") && receipt.textContent.includes("<img>保留这项分歧") &&
      !receipt.querySelector("img") && receipt.textContent.includes("300 ms") && receipt.scrollWidth <= receipt.clientWidth + 1,
      "the right reply and actual duration remain legible on a narrow screen");
    const direct = window.KagentRun.receipt({user:"材料",action:"research",mode:"model",execution_trace:{
      steps:[{...completed,dispatch:{...completed.dispatch,workflow:null}}]}});
    check(direct.textContent.includes("用户 → 研究方法审读") && !direct.textContent.includes("编排器"),
      "a direct consultation is never attributed to the workflow orchestrator");
    const failed = window.KagentRun.receipt({action:"research",mode:"model",execution_trace:{
      steps:[{...step,state:"failed",output:"请求超时"}]}});
    check(failed.textContent.includes("请求超时") && !failed.textContent.includes("研究方法审读 → 工作流编排器"),
      "a failed call shows the error without inventing a reply");

    window.KagentWorkflows.open(review);
    await waitFor(() => chosen()?.dataset.workflowId === review && !get("copy").disabled,
      "a different advanced preset can be selected from the chooser");
    check(get("copy").textContent.includes("复制为自定义"), "the built-in action explicitly identifies a custom copy");
    get("copy").click();
    check(!get("step").disabled && get("step").checkVisibility() && get("config").checkVisibility() &&
      !get("step-preview").checkVisibility() && document.activeElement === get("title") && get("use").disabled && !saves.length,
      "copying creates an editable unsaved draft without changing the shipped workflow");
    get("save").click();
    const copy = await waitFor(() => saves[0], "saving persists the custom copy");
    const roundtable = presets.find(preset => preset.id === review);
    check(copy.previous === null && copy.template.id !== review && !copy.template.builtin &&
      JSON.stringify(copy.template.steps) === JSON.stringify(roundtable.steps) && row(review),
      "the custom copy has its own identity and preserves the shipped graph and specialist assignments");
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST",body:String(error.stack || error)});
  }
};
