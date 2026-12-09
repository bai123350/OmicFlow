module.exports = async function planVariants() {
  const get = id => document.getElementById(id);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  async function waitFor(check, message) {
    for (let i = 0; i < 150; i++) {
      const found = check();
      if (found) return found;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  }
  const project = {name:"实验",path:"C:\\Research\\Variant"};
  const other = {name:"另一项目",path:"C:\\Research\\OtherVariant"};
  const base = "baseline-plan", child = "variant-plan";
  const steps = ["node-a","node-b"].map((host,i) => ({
    ordinal:i + 2, kind:"metrics", host, workdir:"/results/base", state:"succeeded", dependencies:[],
  }));
  const changes = {variable:"seed", baseline_value:"1", variant_value:"2", reason:"相同设置下核对重复运行",
    targets:[{ordinal:2,workdir:"/results/new-a"},{ordinal:3,workdir:"/results/new-b"}]};
  const history = {parent_id:base,child_id:child,changes,state:"failed",failure:"node-b 缺少 metrics.csv"};
  const stats = {n:2,mean:0,min:0,max:0};
  const makeResult = valid => ({metric:"score",status:valid ? "comparable" : "insufficient",
    split_verification:"declaration_only",reasons:valid ? [] : ["采集失败"],rows:[
      {host:"node",split:"test",stats,unit:"fraction"}, {host:"node",split:"test",stats:valid ? {...stats,mean:0.5,max:1} : null,unit:"fraction"},
    ]});
  const comparisons = steps.map((s,i) => ({host:s.host,ordinal:s.ordinal,baseline_workdir:s.workdir,
    variant_workdir:changes.targets[i].workdir,baseline_state:"succeeded",variant_state:i ? "failed" : "succeeded",
    variant_failure:i ? history.failure : "",change_check:{status:"declared",detail:"种子来自用户说明。"},results:[makeResult(!i)]}));
  const readArgs = [], submitted = [];
  let created = false, delayed = false, finishRead;
  const native = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (name, args) => {
    if (name === "research_plan") return {task_id:args.taskId, topic:"任务", goal:"核对重复实验", project:project.path,
      phase:"已完成",report:"已采集",steps,comparisons:[],source_urls:[]};
    if (name === "research_experiment_family") {
      readArgs.push(args);
      if (delayed) return new Promise(resolve => { finishRead = resolve; });
      if (args.projectPath !== project.path || args.sessionId !== 1) return null;
      if (args.taskId === base) return {can_derive:true, parent:null, children:created ? [history] : [], comparisons:[]};
      return {can_derive:false, parent:history, children:[], comparisons};
    }
    if (name === "derive_research_experiment") {
      submitted.push(args);
      if (submitted.length === 1) throw Error("保存应答中断");
      created = true;
      return child;
    }
    return native(name, args);
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await waitFor(() => window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled, "initial project session");
    window.OmicFlowTasks.open(base, true);
    const create = get("plan-variant-create");
    await waitFor(() => !create.hidden, "completed plan offers a derived experiment");
    function fill() {
      create.querySelector("summary").click();
      for (const [id,key] of [["variant-variable","variable"],["variant-baseline","baseline_value"],["variant-value","variant_value"],["variant-reason","reason"]]) {
        get(id).value = changes[key];
      }
      const dirs = [...get("variant-directories").querySelectorAll("input")];
      check(dirs.length === 2 && !dirs[0].value && !dirs[1].value, "require a prepared directory on each inherited host");
      dirs.forEach((input,i) => input.value = changes.targets[i].workdir);
      return dirs;
    }
    const dirs = fill();
    get("task-history-reload").click();
    await waitFor(() => readArgs.length >= 2, "plan refresh reaches the current scoped family");
    check(get("variant-variable").value === "seed" && dirs[1].value === "/results/new-b", "refresh preserves the in-progress draft");
    get("variant-submit").click();
    await waitFor(() => !get("variant-error").hidden, "show the failed acknowledgement");
    window.OmicFlowTasks.open(base, true);
    await waitFor(() => !create.hidden, "reopen the baseline after losing the acknowledgement");
    fill();
    get("variant-submit").click();
    await waitFor(() => get("plan-variant-history").querySelector(".variant-comparison"), "new variant opens and displays its baseline comparison");
    check(submitted.length === 2 && submitted[0].requestId === submitted[1].requestId &&
      submitted[1].projectPath === project.path && submitted[1].sessionId === 1 && submitted[1].parentId === base &&
      JSON.stringify(submitted[1].changes) === JSON.stringify(changes), "retry reuses the request ID and sends only the current scope and declared change");
    const pairs = [...get("plan-variant-history").querySelectorAll(".variant-comparison")];
    check(pairs[0].textContent.includes("用户声明") && pairs[0].textContent.includes("种子来自用户说明") &&
      pairs[0].querySelectorAll("tbody tr")[0].cells[2].textContent === "0" &&
      pairs[0].querySelectorAll("tbody tr")[1].cells[2].textContent === "0.5" &&
      pairs[1].querySelectorAll("tbody tr")[1].cells[2].textContent === "—" && pairs[1].textContent.includes(history.failure),
      "a measured zero, changed metric and missing result remain distinct alongside the failure and variable evidence");
    get("plan-variant-history").querySelector("button").click();
    const childLink = await waitFor(() => [...get("plan-variant-history").querySelectorAll("button")].find(b => b.title === child),
      "baseline retains a navigable failed attempt");
    check(get("plan-variant-history").textContent.includes(history.failure) && !create.hidden, "failed attempt remains visible from the original plan");
    childLink.click();
    await waitFor(() => get("plan-variant-history").querySelector(".variant-comparison"), "reopen the same attempt");
    delayed = true;
    get("task-history-reload").click();
    await waitFor(() => finishRead, "hold a scoped family read in flight");
    await window.KagentChat.selectSession(null, 1);
    finishRead({parent:history,can_derive:false,children:[],comparisons});
    await new Promise(resolve => setTimeout(resolve, 20));
    check(get("plan-variants").hidden && !get("plan-variant-history").childElementCount, "late results cannot cross a session boundary");
    const count = readArgs.length;
    window.KagentNavigation.openWorkspace(other);
    window.OmicFlowTasks.open(base, true);
    await waitFor(() => get("task-history-summary").textContent.includes(base), "other project opened the historical receipt");
    check(get("plan-variants").hidden && readArgs.length === count, "a different project does not fetch the older plan's experiment family");
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST",body:String(error.stack || error)});
  }
};
