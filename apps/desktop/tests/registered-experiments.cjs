module.exports = async function registeredExperiments() {
  const get = id => document.getElementById(id);
  const check = (value, message) => { if (!value) throw Error(message); };
  const wait = async (probe, message) => {
    for (let n = 0; n < 150; n++) {
      const value = probe();
      if (value) return value;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  };
  const change = (id, value) => {
    get(id).value = value;
    get(id).dispatchEvent(new Event("input", {bubbles:true}));
    get(id).dispatchEvent(new Event("change", {bubbles:true}));
  };
  const project = {name:"测站研究",path:"C:\\Research\\Stations"};
  const other = {name:"独立项目",path:"C:\\Research\\Other"};
  const digest = "a".repeat(64), artifactHash = "b".repeat(64);
  const recipes = [], runs = [], starts = [], inspections = [], groupStarts = [];
  const scriptReads = [], matched = [];
  const previews = [];
  const source = 'print("<strong>测站</strong>")\n';
  let snapshotReply;
  let checkStatus;
  let hold = false, finishList;
  const invoke = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (cmd, args) => {
    if (cmd === "experiment_artifact" && args.action === "offline") throw Error("archive missing");
    if (cmd === "watch_resources" && args.host === "node-a") return 42;
    if (cmd === "experiment_recipes") return args.projectPath === project.path ? [...recipes] : [];
    if (cmd === "registered_experiment_runs") {
      if (hold && args.projectPath === project.path) {
        hold = false;
        return new Promise(resolve => { finishList = resolve; });
      }
      return runs.filter(run => run.project === args.projectPath && run.session_id === args.sessionId);
    }
    if (cmd === "inspect_experiment_script") {
      inspections.push(args);
      if (inspections.length === 1) throw Error("SSH connection lost");
      return digest;
    }
    if (cmd === "registered_experiment_script") {
      previews.push(args);
      return {sha256:previews.length === 1 ? artifactHash : digest,source};
    }
    if (cmd === "experiment_script_snapshot") {
      scriptReads.push(args);
      const reply = {run_id:args.requestId,sha256:digest,source};
      return snapshotReply ? snapshotReply(reply) : reply;
    }
    if (cmd === "save_experiment_recipe") {
      const recipe = args.lockEnvironment ? {...args.recipe,environment_lock:{
        sha256:"3".repeat(64),manifest:{python:"3.11"},inputs:{matrix:digest},companions:{samples:artifactHash}
      }} : args.recipe;
      recipes.push(recipe);
      return recipe;
    }
    if (cmd === "start_matched_comparison") {
      matched.push(args);
      return {run_id:args.requestId,project:args.projectPath,session_id:args.sessionId,
        recipe:recipes.at(-1),input:"matrix"};
    }
    if (cmd === "start_experiment_repetitions") {
      groupStarts.push(args.requestId);
      const {seeds,params,input,timeout_seconds,budget_seconds} = args.repetitions;
      check(seeds.join(",") === "1,2,3" && timeout_seconds === 10 && budget_seconds === 30 &&
        params.subset === "all" && !Object.hasOwn(params,"seed"), "explicit per-run and aggregate budgets with fixed settings");
      const saved = runs.filter(run => run.replication_id === args.requestId);
      const group = seeds.map((seed,i) => ({run_id:saved.find(run => run.params.seed === seed)?.run_id || (i ? crypto.randomUUID() : args.requestId),replication_id:args.requestId,
        project:args.projectPath,session_id:args.sessionId,recipe:args.expectedRecipe,input,params:{...params,seed},timeout_seconds,
        receipt:{status:i === 1 ? "failed" : "succeeded",metrics:i === 1 ? {} : {score:Number(seed)*2},error:i === 1 ? "seed 2 failed" : null}}));
      if (groupStarts.length === 1) {
        // SQLite reloads the newest member first. Only the first seed has a receipt.
        runs.unshift(...group.map((run,i) => i ? {...run,receipt:null} : run).reverse());
        throw Error("group reply lost");
      }
      for (const run of group) {
        const index = runs.findIndex(record => record.run_id === run.run_id);
        if (index < 0) runs.unshift(run);
        else runs[index] = run;
      }
      return group;
    }
    if (cmd === "start_registered_experiment") {
      starts.push(args);
      const found = runs.find(row => row.run_id === args.requestId);
      if (found && !found.receipt) found.receipt = {status:"running",run_dir:"/srv/stations/out/" + args.requestId,metrics:{},artifacts:[]};
      if (found) return found;
      const run = {run_id:args.requestId, project:args.projectPath, session_id:args.sessionId, recipe:args.expectedRecipe,baseline_id:args.baselineId || null,
        input:args.input, params:args.params, timeout_seconds:args.timeoutSeconds, helper:"/opt/probe.py",
        receipt:{status:"running",run_dir:"/srv/stations/out/" + args.requestId,metrics:{},artifacts:[],stdout_tail:"",stderr_tail:""}};
      runs.unshift(run);
      if (starts.length === 1) { run.receipt = null; throw Error("reply lost"); }
      return run;
    }
    if (cmd === "refresh_registered_experiment") {
      const run = runs.find(row => row.run_id === args.requestId);
      if (checkStatus) return checkStatus(run);
      if (run.recipe.dataset_output) {
        run.receipt = {...run.receipt, status:"succeeded", artifacts:[{name:run.recipe.dataset_output,sha256:artifactHash}],
          metrics:{}, input_sha256:"c".repeat(64), script_sha256:digest};
        return run;
      }
      const failed = run.params.subset === "paired";
      run.receipt.input_check = {version:1,rows:12,blocked:false,rules_sha256:artifactHash,input_sha256:"c".repeat(64),
        issues:[{rule:0,code:"range",count:2,first_row:2}]};
      run.receipt = {...run.receipt,status:failed ? "failed" : "succeeded", metrics:failed ? {} : {rmse:0},
        stdout_bytes:8111,stderr_bytes:failed ? 13 : 0,exit_code:failed ? 5 : 0,
        timeline:["claimed","script_verified","input_verified","process_started","process_exited",
          ...(failed ? ["failed"] : ["collecting_outputs","succeeded"])].map((stage,i) => ({stage,at_ms:1710000000000+i*100})),
        artifacts:failed ? [] : [{name:"plots/residuals.csv",sha256:artifactHash}],stdout_tail:"computed twelve pairs".padStart(4096," "),stderr_tail:failed ? "missing pairs" : "",
        error:failed ? "invalid subset" : null,input_sha256:"c".repeat(64),script_sha256:digest};
      return run;
    }
    if (cmd === "workspace_list_files" && args.host === "node-a" && args.path?.endsWith("/plots")) {
      return {path:args.path,parent:null,truncated:false,entries:[{kind:"file",name:"residuals.csv",path:args.path + "/residuals.csv",size:24,modified:null}]};
    }
    if (cmd === "workspace_preview_file" && args.host === "node-a" && args.path.endsWith("/plots/residuals.csv")) {
      return {kind:"text",content:"actual,residual\n12,0",truncated:false};
    }
    return invoke(cmd, args);
  };
  async function open() {
    if (get("workspace-tools").hidden) get("app-tools-toggle").click();
    get("tools-tab-research").click();
    const entry = get("open-registered-experiments");
    check(entry?.getClientRects().length && !entry.disabled, "project Research offers a reachable registered-experiments entry");
    entry.click();
    await wait(() => get("registered-experiments")?.open, "registered experiment dialog opened");
  }
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    check(!await window.KagentFleet.connectHost("node-a", "/opt/probe.py"), "register the SSH fixture");
    await wait(() => window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled, "project session");
    await open();
    await wait(() => !get("experiment-register-toggle").disabled, "registration available");
    get("experiment-register-toggle").click();
    check(get("experiment-lock").checked,"new Python registrations default to locked execution");
    get("experiment-lock").checked=false;
    for (const [id,value] of Object.entries({name:"station",host:"node-a",root:"/srv/stations",script:"analyze.py",
      inputs:"observations=data/stations.csv",parameters:"subset=all,paired",maximum:"90"})) change("experiment-" + id, value);
    get("experiment-inspect").click();
    await wait(() => get("experiment-registration-status").textContent.includes("SSH connection lost"), "inspection failure displayed");
    check(get("experiment-save").disabled, "unverified recipe cannot be saved");
    get("experiment-inspect").click();
    await wait(() => get("experiment-registration-status").textContent.includes(digest) && !get("experiment-save").disabled, "verified hash displayed and save enabled");
    change("experiment-script", "edited.py");
    check(get("experiment-save").disabled && !get("experiment-registration-status").textContent.includes(digest), "changing the script invalidates inspection");
    change("experiment-script", "analyze.py");
    get("experiment-inspect").click();
    await wait(() => !get("experiment-save").disabled, "reinspect the restored path");
    change("experiment-companions","samples=data/samples.csv");
    get("experiment-save").click();
    await wait(() => !recipes.length && get("experiment-registration-status").textContent.includes("环境锁"),"multiple inputs never silently downgrade");
    change("experiment-companions","");
    get("experiment-registration").querySelector(".experiment-add-check").click();
    const field = key => get("experiment-registration").querySelector('[data-rule="'+key+'"]');
    field("name").value = "temperature";
    field("kind").value = "number";
    field("kind").dispatchEvent(new Event("change"));
    field("max").value = "50";
    field("severity").value = "warn";
    get("experiment-save").click();
    await wait(() => get("experiment-recipe").value === "station", "saved recipe selected");
    const recipe = recipes[0];
    check(recipe.input_check?.rules[0].max === "50" && recipe.input_check.version === 1, "send versioned input checks");
    get("experiment-registration").querySelector("[data-rule]").closest("section").querySelector("button").click();
    const reader = get("experiment-preview");
    check(reader?.querySelector("button") && !previews.length,"review the registered script before launching, on demand");
    reader.querySelector("button").click();
    await wait(() => reader.querySelector(".experiment-error"),"a mismatched digest blocks preview");
    check(!reader.textContent.includes(source),"changed code is withheld");
    reader.querySelector("button").click();
    await wait(() => reader.querySelector("pre")?.textContent === source,"show the verified registration");
    check(!reader.querySelector("strong") && !starts.length && !scriptReads.length &&
      previews.at(-1).expectedRecipe === recipe && previews.at(-1).projectPath === project.path &&
      previews.at(-1).sessionId === 1,"viewing code neither runs the script nor reads historical runs");
    change("experiment-recipe","station");
    check(!reader.textContent.includes(source),"choosing a recipe clears the prior code preview");
    check(!Object.hasOwn(recipe,"dataset_output"), "ordinary metric recipes retain their original contract");
    check(inspections.at(-1).host === "node-a" && inspections.at(-1).projectPath === project.path && recipe.script_sha256 === digest &&
      recipe.inputs.observations === "data/stations.csv" && recipe.parameters.subset.join() === "all,paired", "save the verified recipe with declared inputs and parameter choices");
    change("experiment-timeout","60");
    get("experiment-start").click();
    await wait(() => get("experiment-run-status").textContent.includes("reply lost"), "lost run acknowledgement is actionable");
    const history = get("experiment-runs");
    get("experiment-reload").click();
    await wait(() => history.textContent.includes("等待远端回执"), "reload reads the reserved ID before a remote receipt arrives");
    check(!history.querySelector(".experiment-script-toggle"), "no script read for a reserved run without a measured digest");
    checkStatus = () => { throw Error("old SSH error"); };
    history.querySelector(".experiment-refresh").click();
    await wait(() => history.textContent.includes("old SSH error"), "failed read leaves the pending run retryable");
    checkStatus = null;
    change("experiment-timeout","60");
    get("experiment-start").click();
    await wait(() => get("experiment-run-status").textContent.includes("实验已登记"), "start retry returns a receipt");
    check(!history.textContent.includes("old SSH error"), "successful submission clears the prior status error");
    let first = history.querySelector("article");
    check(starts.length === 2 && starts[0].requestId === starts[1].requestId && starts[0].sessionId === 1 &&
      starts[0].timeoutSeconds === 60 && starts[0].input === "observations" && starts[0].params.subset === "all" &&
      starts[0].expectedRecipe?.script_sha256 === digest && !starts[0].baselineId, "idempotent independent start carries the shown recipe snapshot, chosen inputs and timeout");
    first.querySelector(".experiment-refresh").click();
    await wait(() => history.textContent.includes("residuals.csv"), "refresh reads scientific results");
    check(history.textContent.includes("首次第 2 行，共 2 处") && history.textContent.includes("仅警告") &&
      history.textContent.includes("temperature"), "preview only the first warning but include the full count");
    check(history.textContent.includes(artifactHash) && history.textContent.includes("computed twelve pairs") &&
      history.textContent.includes("/srv/stations/out/") && history.querySelector("dd[data-metric=rmse]")?.textContent === "0", "actual numeric zero, log, path and artifact digest remain visible");
    first = history.querySelector("article");
    check(first.querySelectorAll(".experiment-timeline time").length === 7 &&
      first.querySelector(".experiment-timeline time").dateTime === "2024-03-09T16:00:00.000Z" &&
      first.textContent.includes("退出码 0") && first.textContent.includes("8111") && first.textContent.includes("仅显示末尾") &&
      first.textContent.includes("stderr · 0"), "recorded times, zero exit and the difference between empty and partial logs");
    check(!scriptReads.length && first.querySelector(".experiment-script-toggle"), "the run offers an on-demand script snapshot");
    first.querySelector(".experiment-script-toggle").click();
    await wait(() => first.querySelector(".experiment-script-source")?.textContent === source, "render the exact script with literal markup and line endings");
    check(!first.querySelector(".experiment-script-source strong") && scriptReads.length === 1 &&
      Object.keys(scriptReads[0]).sort().join() === "projectPath,requestId,sessionId" &&
      scriptReads[0].projectPath === project.path && scriptReads[0].requestId === starts[0].requestId && scriptReads[0].sessionId === 1,
      "script lookup sends only scoped run identity and does not interpret source as HTML");
    first.querySelector(".experiment-repeat").click();
    check(get("experiment-baseline").checked && !get("experiment-baseline").disabled &&
      get("experiment-baseline-note").textContent.includes(starts[0].requestId), "a successful run offers an explicit control pinned to its input");
    get("experiment-start").click();
    check(starts.length === 2, "unchanged parameters cannot be submitted as a control");
    const param = get("experiment-parameters-run").querySelector("select");
    param.value = "paired";
    param.dispatchEvent(new Event("change",{bubbles:true}));
    const diff = get("experiment-diff");
    check(diff.querySelector('[data-difference="changed"]')?.textContent.includes("params.subset"),"parameter change not explained");
    diff.querySelector("button").click();
    await wait(() => diff.textContent.includes("archive missing"),"missing archive not identified");
    check(diff.textContent.includes("不能复用") && starts.length === 2,"verification started a run or permitted reuse");
    get("experiment-start").click();
    await wait(() => history.querySelectorAll("article").length === 2, "new parameters create a separate run");
    const second = [...history.querySelectorAll("article")].find(el => el.dataset.runId === starts[2].requestId);
    second.querySelector(".experiment-refresh").click();
    await wait(() => history.textContent.includes("invalid subset"), "failed control result and stderr are available");
    const failed = [...history.querySelectorAll("article")].find(el => el.dataset.runId === starts[2].requestId);
    check(failed.textContent.includes("退出码 5") && !failed.textContent.includes("收集产物") &&
      failed.querySelector(".experiment-timeline li:last-child").textContent.includes("失败"),
      "a failed process never invents an output collection step");
    check(history.querySelector('[data-run-id="' + starts[0].requestId + '"] .experiment-script-source')?.textContent === source && scriptReads.length === 1,
      "a sibling's status update preserves the open script without reading it again");
    check(starts[2].requestId !== starts[0].requestId && starts[2].baselineId === starts[0].requestId &&
      second.textContent.includes(starts[0].requestId) && history.textContent.includes("missing pairs") && history.textContent.includes("residuals.csv"), "failed control and successful baseline retained");
    history.querySelector(".experiment-file").click();
    await wait(() => !get("registered-experiments").open && get("tools-host").value === "node-a" &&
      get("files-preview").matches(":modal") && get("files-preview-content").textContent.includes("actual,residual") &&
      get("files-path").value.endsWith("/" + starts[0].requestId + "/plots"),
    "nested result opens the correct remote directory and file preview");
    get("files-preview-close").click();
    await open();
    await wait(() => get("experiment-runs").querySelectorAll("article").length === 2, "reopening rehydrates both runs");
    get("experiment-close").click();
    recipes[0] = {...recipe,script_sha256:"e".repeat(64),parameters:{...recipe.parameters,seed:["1","2","3"]}};
    await open();
    const historical = await wait(() => [...get("experiment-runs").querySelectorAll("article")].find(el => el.dataset.runId === starts[0].requestId), "reopen an older script version");
    const toggle = historical.querySelector(".experiment-script-toggle");
    snapshotReply = data => ({...data, sha256:recipes[0].script_sha256});
    toggle.click();
    await wait(() => historical.querySelector(".experiment-script .experiment-error"), "reject code from a different script version");
    check(!historical.textContent.includes(source), "do not show a replacement script as historical code");
    snapshotReply = () => { throw Error("Snapshot unavailable"); };
    toggle.click();
    await wait(() => historical.textContent.includes("Snapshot unavailable"), "failed reads offer a retry");
    snapshotReply = null;
    toggle.click();
    await wait(() => historical.textContent.includes(source), "read the historical script even after re-registration");
    toggle.click();
    check(!historical.textContent.includes(source), "collapsing the snapshot drops its code");
    historical.querySelector(".experiment-repeat").click();
    check(!get("experiment-baseline").checked && get("experiment-baseline").disabled,
      "a replacement registered under the same name cannot be compared as the same script");
    get("experiment-start").click();
    await wait(() => starts.length === 4 && !get("experiment-run-form").querySelector("fieldset").disabled, "an independent rerun of the new script is available");
    check(!starts[3].baselineId && starts[3].expectedRecipe.script_sha256 === recipes[0].script_sha256,
      "the independent rerun uses the shown current script snapshot");
    get("experiment-repetitions").click();
    change("experiment-timeout", "10");
    for (const input of get("experiment-seeds").querySelectorAll("input")) input.click();
    check(get("experiment-budget").textContent.includes("30"), "total budget shown before submission");
    get("experiment-start").click();
    await wait(() => get("experiment-run-status").textContent.includes("group reply lost"), "interrupted group reported");
    get("experiment-close").click();
    await open();
    await wait(() => history.textContent.includes("等待远端回执"), "restore partially acknowledged group");
    check(history.textContent.includes("刷新仅查询原编号，不会启动计算"), "explain unconfirmed read-only status");
    const originalIds = runs.filter(run => run.replication_id).map(run => run.run_id);
    let failStaleRead;
    checkStatus = () => new Promise((resolve, reject) => { failStaleRead = reject; });
    history.querySelector('[data-run-id="' + originalIds[0] + '"] .experiment-refresh').click();
    await wait(() => failStaleRead, "hold a seed status read in flight");
    get("experiment-repetitions").click();
    change("experiment-timeout", "10");
    for (const input of get("experiment-seeds").querySelectorAll("input")) input.click();
    get("experiment-start").click();
    await wait(() => history.textContent.includes("2–6 (n=2)") && history.textContent.includes("seed 2 failed"), "failed seed and range across successful replicates are visible");
    failStaleRead(Error("stale SSH error"));
    checkStatus = null;
    await new Promise(resolve => setTimeout(resolve, 30));
    check(!history.textContent.includes("stale SSH error"), "a delayed read error cannot replace a newer group receipt");
    check(groupStarts.length === 2 && groupStarts[0] === groupStarts[1] &&
      runs.filter(run => run.replication_id).length === 3 && originalIds.every(id => history.querySelector('[data-run-id="' + id + '"]')),
      "retry after reopening a partial group retains all three original run IDs");
    get("experiment-start").click();
    await wait(() => groupStarts.length === 3 && !get("experiment-run-form").querySelector("fieldset").disabled, "fresh group after completion");
    check(groupStarts[2] !== groupStarts[0], "a fully acknowledged group permits an intentional new group");
    get("experiment-register-toggle").click();
    for (const [id,value] of Object.entries({name:"clean",host:"node-a",root:"/srv/stations",script:"clean.R",
      inputs:"stations=data/stations.csv","dataset-output":"tables/result.tsv",parameters:"",maximum:"60"})) change("experiment-" + id, value);
    get("experiment-inspect").click();
    await wait(() => !get("experiment-save").disabled, "verify the R script");
    get("experiment-lock").checked=false;
    get("experiment-save").click();
    await wait(() => get("experiment-recipe").value === "clean", "select the saved dataset recipe");
    check(get("experiment-description").textContent.includes("tables/result.tsv"), "show the output file before starting");
    get("experiment-start").click();
    const dataset = await wait(() => [...history.querySelectorAll("article")].find(row => row.textContent.includes("clean.R")), "find the dataset run");
    check(starts.at(-1).expectedRecipe.dataset_output === "tables/result.tsv", "run binds the declared dataset path");
    dataset.querySelector(".experiment-refresh").click();
    await wait(() => history.textContent.includes("已核验输出数据集"), "dataset receipt is accepted without metrics");
    get("experiment-close").click();
    await open();
    const reopenedDataset = await wait(() => [...history.querySelectorAll("article")].find(row => row.textContent.includes("已核验输出数据集")), "rehydrate the dataset receipt");
    check(reopenedDataset.textContent.includes("tables/result.tsv") && reopenedDataset.textContent.includes(artifactHash) &&
      !reopenedDataset.querySelector("dd[data-metric]"), "show the verified path and digest for a dataset-only run");
    get("experiment-close").click();
    await wait(() => !get("registered-experiments").open, "close before testing reconnect");
    const original = runs.find(run => run.recipe.dataset_output);
    const offline = {...original, run_id:crypto.randomUUID(), receipt:{...original.receipt,status:"running",artifacts:[], stdout_tail:"batch 1"}};
    const unacknowledged = {...original, run_id:crypto.randomUUID(), receipt:null};
    for (const run of runs) if (run.receipt?.status === "running") run.receipt.status = "succeeded";
    runs.push(offline, unacknowledged);
    const checks = [];
    let available = false, complete = false;
    checkStatus = run => {
      checks.push(run.run_id);
      if (!available) throw Error("SSH temporarily offline");
      run.receipt = complete ? original.receipt : {...run.receipt, stdout_tail:"batch 2"};
      return run;
    };
    const timers = new Map(), realTimeout = window.setTimeout, realClear = window.clearTimeout;
    let timerId = 0;
    window.setTimeout = (fn, ms, ...args) => {
      if (![5000,10000,20000,40000,60000].includes(ms)) return realTimeout(fn, ms, ...args);
      timers.set(--timerId, {ms, fire:() => fn(...args)});
      return timerId;
    };
    window.clearTimeout = id => { if (!timers.delete(id)) realClear(id); };
    const tick = ms => {
      for (const [id, timer] of [...timers]) if (timer.ms === ms) { timers.delete(id); timer.fire(); }
    };
    const offlineRow = () => history.querySelector('[data-run-id="' + offline.run_id + '"]');
    try {
      await open();
      await wait(offlineRow, "offline run restored");
      for (const delay of [5000,10000,20000,40000,60000,60000]) {
        const count = checks.length;
        tick(delay);
        await wait(() => checks.length === count + 1 && !offlineRow().querySelector(".experiment-refresh")?.disabled &&
          offlineRow().textContent.includes("SSH temporarily offline"), "automatic status retry at " + delay);
        check(offlineRow().textContent.includes("batch 1"), "preserve the last measured output while offline");
      }
      available = true;
      tick(60000);
      await wait(() => offlineRow().textContent.includes("batch 2") && !offlineRow().textContent.includes("SSH temporarily offline"),
        "network recovery updates the last known log without reopening the panel");
      available = false;
      tick(5000);
      await wait(() => offlineRow().textContent.includes("SSH temporarily offline") && offlineRow().textContent.includes("10 秒后"),
        "a successful status read resets the retry interval");
      available = true;
      offlineRow().querySelector(".experiment-refresh").click();
      await wait(() => offlineRow().textContent.includes("batch 2") && !offlineRow().textContent.includes("SSH temporarily offline"), "manual recovery bypasses the backoff");
      const recovered = checks.length;
      tick(10000);
      check(checks.length === recovered, "manual refresh invalidates the pending slow retry");
      complete = true;
      tick(5000);
      await wait(() => offlineRow().textContent.includes("已核验输出数据集"), "healthy polling resumes at its usual interval");
      tick(5000);
      tick(60000);
      check(checks.length === recovered + 1 && checks.every(id => id === offline.run_id),
        "terminal runs stop polling and unacknowledged single runs are not retried automatically");
      offline.receipt = {...original.receipt,status:"running"};
      get("experiment-close").click();
      await open();
      await wait(offlineRow, "reopen the running fixture");
      const scheduled = [...timers.values()].filter(timer => timer.ms === 5000);
      check(scheduled.length > 0, "running view scheduled a status check");
      get("experiment-close").click();
      await new Promise(resolve => realTimeout(resolve, 30));
      for (const timer of scheduled) timer.fire();
      check(checks.length === recovered + 1, "closing the panel fences queued status checks");
    } finally {
      window.setTimeout = realTimeout;
      window.clearTimeout = realClear;
      checkStatus = null;
    }
    // This pending ID came only from run history, as on a fresh desktop launch.
    const wrong = [
      {question:"数据集计算：项目对话"}, {replication_id:crypto.randomUUID()}, {baseline_id:original.run_id},
      {recipe:{...original.recipe,script_sha256:"f".repeat(64)}}, {recipe:{...original.recipe,dataset_output:"other.tsv"}},
      {recipe:{...original.recipe,inputs:{stations:"other.csv"}}}, {timeout_seconds:10}, {params:{mode:"other"}}
    ];
    runs.unshift(...wrong.map(fields => ({...unacknowledged, run_id:crypto.randomUUID(), ...fields})));
    await open();
    await wait(() => history.querySelector('[data-run-id="' + unacknowledged.run_id + '"]'), "restore unacknowledged panel, chat and replicate runs");
    change("experiment-recipe", original.recipe.name);
    get("experiment-start").click();
    await wait(() => get("experiment-run-status").textContent.includes("实验已登记"), "retry the restored panel selection");
    check(starts.at(-1).requestId === unacknowledged.run_id, "persisted matching single-panel ID wins across a fresh view");
    const existingIds = new Set(runs.map(run => run.run_id));
    get("experiment-start").click();
    await wait(() => !get("experiment-run-form").querySelector("fieldset").disabled, "new submission acknowledged");
    check(!existingIds.has(starts.at(-1).requestId),
      "an acknowledged run permits an intentional independent run with the same settings");
    let settleSnapshot;
    snapshotReply = data => new Promise(resolve => { settleSnapshot = () => resolve(data); });
    history.querySelector(".experiment-script-toggle").click();
    await wait(() => settleSnapshot, "start a read before changing conversation");
    get("experiment-close").click();
    hold = true;
    await open();
    await wait(() => finishList, "hold a read in the first conversation");
    await window.KagentChat.selectSession(null, 1);
    await wait(() => !get("registered-experiments").open, "session change closes the prior scope");
    await open();
    finishList(runs);
    finishList = null;
    settleSnapshot();
    await wait(() => get("experiment-recipe").value === "station" && !get("experiment-runs").querySelector("article"), "shared project recipes, separate session runs");
    check(!history.textContent.includes(source), "a delayed script response stays out of another conversation");
    get("experiment-register-toggle").click();
    for (const [id,value] of Object.entries({name:"paired",host:"node-a",root:"/srv/stations",
      script:"compare.py",inputs:"matrix=values.csv",companions:"samples=samples.csv",maximum:"60"})) change("experiment-" + id, value);
    get("experiment-inspect").click();
    await wait(() => !get("experiment-save").disabled, "verified comparison script");
    get("experiment-save").click();
    await wait(() => get("experiment-recipe").value==="paired","register the locked comparison");
    check(get("experiment-description").textContent.includes("3".repeat(64)) &&
      get("experiment-description").textContent.includes("samples.csv") &&
      get("experiment-description").textContent.includes(artifactHash),"show the server lock and companion hashes");
    const voiceId=crypto.randomUUID(), request=crypto.randomUUID();
    const scope={projectPath:project.path,sessionId:window.KagentChat.sessionId};
    const compare=(ctx,matrix)=>window.KagentExperiments.startComparison(ctx,matrix,artifactHash,8,request,voiceId);
    await compare({...scope,sessionId:0},digest).then(()=>check(false,"rejected stale session"),()=>{});
    check(!matched.length,"never submit from a stale study panel");
    await compare(scope,digest);
    check(matched.length===1 && matched[0].studyId===8 && matched[0].voiceId===voiceId &&
      matched[0].requestId===request && matched[0].matrixSha===digest && matched[0].samplesSha===artifactHash &&
      !matched[0].recipe && !matched[0].script,"send the scope and immutable measurements only");
    await compare(scope,"c".repeat(64)).then(()=>check(false,"reject mismatched matrix response"),()=>{});
    get("experiment-close").click();
    hold = true;
    await open();
    await wait(() => finishList, "delayed project read");
    window.KagentNavigation.openWorkspace(other);
    await wait(() => !get("registered-experiments").open, "project switch closes prior results");
    await open();
    finishList(runs);
    await new Promise(resolve => setTimeout(resolve, 50));
    check(!get("experiment-runs").textContent.includes("residuals.csv") && !get("experiment-recipe").value, "late results do not appear in a new project");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (e) { await fetch("/report", {method:"POST",body:String(e.stack || e)}); }
};
