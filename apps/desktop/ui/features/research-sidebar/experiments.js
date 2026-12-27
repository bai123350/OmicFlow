"use strict";

(() => {
  const get = id => document.getElementById("experiment-" + id);
  const dialog = document.getElementById("registered-experiments");
  const entry = document.getElementById("open-registered-experiments");
  const invoke = (name, args) => window.KagentNavigation.invoke(name, args);
  const tr = (zh, en) => window.KagentLocale.text(zh, en);
  const unconfirmed = new Map();
  const pollInterval = 5000;
  const maxRetryDelay = 60000;
  let active = null;
  let inspection = 0;
  let verified = null;

  function node(tag, value, literal = false) {
    const el = document.createElement(tag);
    el.textContent = value;
    if (literal) el.translate = false;
    return el;
  }
  function options(select, values) {
    select.replaceChildren(...values.map(value => {
      const option = new Option(value, value);
      option.translate = false;
      return option;
    }));
  }
  function status(id, value = "", error = false) {
    const el = get(id);
    el.textContent = value;
    el.classList.toggle("experiment-error", error);
  }
  function scope() {
    return {projectPath:document.body.dataset.view === "workspace" && history.state?.project?.path,
      sessionId:window.KagentChat?.sessionId};
  }
  function current(view) {
    const here = scope();
    return active === view && dialog.open && here.projectPath === view.scope.projectPath && here.sessionId === view.scope.sessionId;
  }
  function sync() {
    const here = scope();
    entry.hidden = !(here.projectPath && Number.isSafeInteger(here.sessionId));
    if (active && !current(active)) {
      for (const timer of active.timers.values()) clearTimeout(timer);
      active = null;
      if (dialog.open) dialog.close();
      get("runs").replaceChildren();
      get("preview").replaceChildren();
      get("recipe").replaceChildren();
      get("registration").reset();
      invalidateHash();
    }
  }
  function refreshHosts() {
    const selected = get("host").value;
    const hosts = window.KagentFleet.nodes().filter(host => !host.local).map(host => host.host);
    if (hosts.length === get("host").length && hosts.every((host, i) => get("host").options[i].value === host)) return;
    options(get("host"), hosts);
    if (hosts.includes(selected)) get("host").value = selected;
    if (selected !== get("host").value) invalidateHash();
  }
  function clearForm() {
    get("registration").reset();
    get("registration").hidden = true;
    get("register-toggle").setAttribute("aria-expanded", "false");
    get("run-form").hidden = true;
    get("run-form").querySelector("fieldset").disabled = false;
    get("catalog-status").textContent = "";
    get("run-status").textContent = "";
    get("description").textContent = "";
    for (const id of ["recipe","input","parameters-run","runs","preview"]) get(id).replaceChildren();
    invalidateHash();
  }
  async function load(view) {
    get("register-toggle").disabled = true;
    get("reload").hidden = true;
    status("catalog-status", tr("正在读取实验…", "Loading experiments…"));
    try {
      const [recipes, runs] = await Promise.all([
        invoke("experiment_recipes", {projectPath:view.scope.projectPath}),
        invoke("registered_experiment_runs", {...view.scope,showScores:true}),
      ]);
      if (!current(view)) return;
      view.recipes = recipes;
      view.runs = runs.filter(run => run.project === view.scope.projectPath && run.session_id === view.scope.sessionId);
      const stored = new Set(view.runs.map(run => run.run_id));
      for (const [key,id] of unconfirmed) if (stored.has(id)) unconfirmed.delete(key);
      get("register-toggle").disabled = false;
      renderRecipes();
      renderRuns(view);
      if (view.focusRun) {
        const row = [...get("runs").children].find(item => item.dataset.runId === view.focusRun);
        if (row) { row.tabIndex = -1; row.focus(); }
        else status("run-status", tr("当前会话没有这次实验的记录。", "This run was not found in this chat."), true);
        view.focusRun = null;
      }
      schedule(view);
    } catch (error) {
      if (!current(view)) return;
      status("catalog-status", String(error), true);
      get("reload").hidden = false;
    }
  }
  function invalidateHash() {
    inspection++;
    verified = null;
    get("save").disabled = true;
    get("inspect").disabled = false;
    status("registration-status");
  }
  const script = () => ({host:get("host").value, root:get("root").value.trim(), script:get("script").value.trim()});
  async function inspect() {
    const view = active;
    if (!view || !current(view)) return;
    const paths = script();
    if (!paths.host) {
      status("registration-status", tr("请先在设置中添加 SSH 服务器。", "Add an SSH server in Settings first."), true);
      return;
    }
    if (!get("root").reportValidity() || !get("script").reportValidity()) return;
    invalidateHash();
    const ticket = inspection;
    get("inspect").disabled = true;
    status("registration-status", tr("正在读取远端脚本…", "Reading the remote script…"));
    try {
      const hash = await invoke("inspect_experiment_script", {projectPath:view.scope.projectPath, ...paths});
      if (!current(view) || ticket !== inspection) return;
      if (typeof hash !== "string" || !/^[a-f0-9]{64}$/.test(hash)) throw Error(tr("未收到有效的脚本摘要。", "The server returned an invalid script digest."));
      verified = {paths, hash};
      status("registration-status", "SHA-256 · " + hash);
      get("save").disabled = false;
    } catch (error) {
      if (current(view) && ticket === inspection) status("registration-status", String(error), true);
    } finally {
      if (current(view) && ticket === inspection) get("inspect").disabled = false;
    }
  }
  function mapping(text, enumerated) {
    const pairs = new Map();
    for (const line of text.split(/\r?\n/).map(s => s.trim()).filter(Boolean)) {
      const split = line.indexOf("=");
      const key = line.slice(0, split).trim();
      const value = line.slice(split + 1).trim();
      const values = enumerated ? value.split(",").map(s => s.trim()) : [value];
      if (split < 1 || !key || pairs.has(key) || values.some(s => !s) || new Set(values).size !== values.length) {
        throw Error(tr("请检查这一行的名称、格式与重复值：", "Check the name, format and duplicate values on this line: ") + line);
      }
      pairs.set(key, enumerated ? values : value);
    }
    return Object.fromEntries(pairs);
  }
  function checkEditor() {
    const panel = node("details",""), fields = node("div","");
    const version = Object.assign(node("input",""), {type:"number", min:1, max:2147483647, defaultValue:"1"});
    const label = node("label",tr("规则版本","Rule version"));
    label.append(version);
    const add = action("experiment-add-check","添加必填列","Add required column",() => {
      const row = node("section",""), grid = node("div","");
      grid.className = "experiment-fields";
      function field(key, title, props = {}, choices) {
        const control = Object.assign(node(choices ? "select" : "input",""),props);
        control.dataset.rule = key;
        if (choices) for (const [value,text] of Object.entries(choices)) control.add(new Option(text,value));
        const group = node("label",title);
        if (control.type === "checkbox") group.className = "experiment-baseline-label";
        group.append(control);
        grid.append(group);
        return control;
      }
      const name = field("name",tr("列名","Column"),{required:true,maxLength:128});
      const kind = field("kind",tr("类型","Type"),{},{
        text:tr("文本","Text"),number:tr("数值","Number"),integer:tr("整数","Integer")});
      field("unit",tr("单位（可选）","Unit (optional)"),{maxLength:48});
      field("severity",tr("不符合时","On failure"),{},{block:tr("阻断","Block"),warn:tr("警告","Warn")});
      field("missing_pct",tr("允许缺失 (%)","Missing limit (%)"),{type:"number",required:true,min:0,max:100,value:0});
      field("unique",tr("非空键唯一","Unique non-empty keys"),{type:"checkbox"});
      const numeric = [
        field("min",tr("最小值（可选）","Minimum (optional)"),{type:"number",step:"any"}),
        field("max",tr("最大值（可选）","Maximum (optional)"),{type:"number",step:"any"}),
        field("outliers",tr("检查离群值（1.5 × IQR）","Check outliers (1.5 × IQR)"),{type:"checkbox"}),
      ];
      kind.onchange = () => numeric.forEach(input => { input.disabled = kind.value === "text"; });
      kind.onchange();
      row.append(grid,action("","移除此列","Remove column",() => { row.remove(); update(); }));
      fields.append(row);
      update();
      name.focus();
    });
    function update() {
      add.disabled = fields.childElementCount >= 16;
      version.required = Boolean(fields.childElementCount);
      version.disabled = !version.required;
    }
    panel.append(node("summary",tr("启动前检查输入（可选）","Check input before launch (optional)")),
      node("p",tr("限 UTF-8 CSV/TSV 主输入，最多 32 MiB。表头按「列名 [单位]」精确匹配，未指定单位时只写列名。空白算缺失。仅返回问题类别、首行位置与计数。",
        "UTF-8 CSV/TSV primary input up to 32 MiB. Use exact headers such as height [cm], or just height without a unit. Blanks count as missing. Only categories, first positions and counts are returned.")),
      label,fields,add);
    get("inputs").closest("label").after(panel);
    get("registration").addEventListener("reset",() => { fields.replaceChildren(); panel.open = false; update(); });
    update();
    return () => {
      const rules = Array.from(fields.children,row => Object.fromEntries(Array.from(row.querySelectorAll("[data-rule]"),control =>
        [control.dataset.rule, control.type === "checkbox" ? !control.disabled && control.checked :
          control.disabled ? "" : control.dataset.rule === "missing_pct" ? control.valueAsNumber : control.value.trim()])));
      return rules.length ? {version:version.valueAsNumber,rules} : null;
    };
  }
  function showChecks(target, schema, receipt) {
    const report = receipt?.input_check;
    const title = tr("输入预检","Input checks") + " v" + schema.version;
    const details = node("details","");
    const warnings = report?.issues.some(i => i.code !== "allowed_missing");
    const result = !report ? (receipt === undefined ? "" : tr(" · 未完成"," · Incomplete")) :
      report.blocked ? tr(" · 已阻断，脚本未启动"," · Blocked before launch") :
      warnings ? tr(" · 仅警告，允许启动"," · Warnings only, launch allowed") : tr(" · 通过"," · Passed");
    details.append(node("summary",title + result));
    if (warnings) details.open = true;
    const reasons = {type:tr("类型错误","Invalid type"),column:tr("缺列","Absent column"),unit:tr("单位不符","Wrong unit"),
      missing:tr("缺失超限","Excess missing"),allowed_missing:tr("允许内缺失","Allowed missing"),
      duplicate:tr("重复键","Duplicate key"),range:tr("越界","Outside range"),outlier:tr("离群","Outlier")};
    for (const [index,rule] of schema.rules.entries()) {
      const parts = [rule.name + (rule.unit ? " ["+rule.unit+"]" : ""),rule.kind,
        tr("缺失 ≤ ","Missing ≤ ") + rule.missing_pct + "%",rule.severity === "warn" ? tr("警告","Warn") : tr("阻断","Block")];
      if (rule.min) parts.push("≥ "+rule.min);
      if (rule.max) parts.push("≤ "+rule.max);
      if (rule.unique) parts.push(tr("唯一键","Unique"));
      if (rule.outliers) parts.push("1.5 × IQR");
      details.append(node("p",parts.join(" · "),true));
      for (const issue of report?.issues || []) {
        if (issue.rule !== index) continue;
        details.append(node("p",reasons[issue.code] + tr(` · 首次第 ${issue.first_row} 行，共 ${issue.count} 处`,
          ` · First at row ${issue.first_row}, ${issue.count} total`)));
      }
    }
    if (report) details.append(node("p",report.rows + tr(" 行 · 规则 SHA-256 "," rows · Rules SHA-256 ") + report.rules_sha256));
    target.append(details);
  }
  async function save(event) {
    event.preventDefault();
    const view = active;
    if (!view || !current(view) || !verified || get("save").disabled) return;
    get("save").disabled = true;
    const verification = verified;
    try {
      const recipe = {name:get("name").value.trim(), ...verification.paths, script_sha256:verification.hash,
        inputs:mapping(get("inputs").value, false), parameters:mapping(get("parameters").value, true), max_seconds:get("maximum").valueAsNumber};
      const dataset = get("dataset-output").value.trim();
      if (dataset) recipe.dataset_output = dataset;
      const checks = readChecks();
      if (checks) recipe.input_check = checks;
      const companions = mapping(get("companions").value,false);
      const lockEnvironment = get("lock").checked;
      if (Object.keys(companions).length) recipe.companions = companions;
      if (recipe.companions && !lockEnvironment) throw Error(tr("附加文件需要环境锁。","Shared inputs require an environment lock."));
      if (lockEnvironment) status("registration-status",tr("正在核对解释器、标准库和全部输入…","Checking Python, its standard library and all inputs…"));
      const saved = await invoke("save_experiment_recipe", {projectPath:view.scope.projectPath, recipe,lockEnvironment});
      if (!current(view)) return;
      if (!saved || saved.name!==recipe.name || saved.script_sha256!==recipe.script_sha256 ||
          (lockEnvironment && !saved.environment_lock?.sha256)) throw Error(tr("没有收到匹配的登记回执。","No matching registration receipt."));
      view.recipes = [...view.recipes.filter(item => item.name !== recipe.name), saved];
      renderRecipes(recipe.name);
      if (verified === verification) {
        get("registration").hidden = true;
        get("register-toggle").setAttribute("aria-expanded", "false");
      }
      status("run-status", tr("已注册脚本。", "Script registered."));
      get("recipe").focus();
    } catch (error) {
      if (current(view) && verified === verification) status("registration-status", String(error), true);
    } finally {
      if (current(view) && verified === verification) get("save").disabled = false;
    }
  }
  function renderRecipes(name) {
    get("preview").replaceChildren();
    const select = get("recipe");
    options(select, active.recipes.map(item => item.name));
    if (name) select.value = name;
    get("run-form").hidden = !select.length;
    status("catalog-status", select.length ? "" : tr("项目尚无已注册脚本。", "This project has no registered scripts."));
    if (select.length) chooseRecipe();
  }
  function chooseRecipe(previous = null) {
    const recipe = active.recipes.find(item => item.name === get("recipe").value);
    if (!recipe) return;
    get("description").textContent = recipe.host + " · " + recipe.root + "/" + recipe.script + " · SHA-256 " + recipe.script_sha256;
    get("preview").replaceChildren(scriptReader(active,recipe));
    if (recipe.input_check) showChecks(get("preview"),recipe.input_check);
    const view = active;
    if (!recipe.environment_lock) get("preview").append(
      window.KagentExperimentPackages.panel(view.scope,recipe,null,() => current(view)));
    if (recipe.dataset_output) get("description").textContent += tr(" · 输出数据集 ", " · Output dataset ") + recipe.dataset_output;
    const lock=recipe.environment_lock;
    get("description").textContent += lock ? tr(" · Python 标准库环境锁 "," · Python standard-library lock ") + lock.sha256
      : tr(" · 环境未锁定"," · Environment unlocked");
    for (const [alias,path] of Object.entries(recipe.companions||{})) {
      get("description").textContent += " · " + alias + " = " + path + " · SHA-256 " + lock.companions[alias];
    }
    options(get("input"), Object.keys(recipe.inputs));
    for (const option of get("input").options) option.textContent = option.value + " · " + recipe.inputs[option.value];
    if (previous && Object.hasOwn(recipe.inputs, previous.input)) get("input").value = previous.input;
    get("parameters-run").replaceChildren();
    for (const [name, values] of Object.entries(recipe.parameters)) {
      const label = node("label","");
      const select = node("select","");
      select.dataset.parameter = name;
      options(select, values);
      if (previous && values.includes(previous.params[name])) select.value = previous.params[name];
      label.append(node("span", name, true), select);
      get("parameters-run").append(label);
    }
    get("timeout").max = recipe.max_seconds;
    get("timeout").value = Math.min(previous?.timeout_seconds ?? recipe.max_seconds, recipe.max_seconds);
    const seeds = recipe.parameters.seed || [];
    get("repetition-box").hidden = seeds.length < 2;
    get("repetitions").checked = false;
    get("seeds").replaceChildren(...seeds.map(seed => {
      const label = node("label", "");
      const checkbox = document.createElement("input");
      checkbox.type = "checkbox";
      checkbox.value = seed;
      label.className = "experiment-baseline-label";
      label.append(checkbox, node("span", seed, true));
      return label;
    }));
    updateBudget();
    active.baseline = previous?.receipt?.status === "succeeded" ? previous : null;
    showBaseline(true);
    explainRerun(previous);
    status("run-status");
  }
  function explainRerun(prior = null) {
    const view = active;
    const recipe = view?.recipes.find(r => r.name === get("recipe").value);
    if (!recipe) return;
    const params = Object.fromEntries(Array.from(get("parameters-run").querySelectorAll("select"), el => [el.dataset.parameter, el.value]));
    if (get("repetitions").checked) params.seed = selectedSeeds();
    window.OmicFlowExperimentDiff.render(get("diff"), {
      runs:view.runs, prior, tr, next:{recipe, input:get("input").value, params, seconds:get("timeout").valueAsNumber},
      verify(run,file) {
        if (!current(view)) throw Error(tr("会话已切换。","Conversation changed."));
        return invoke("experiment_artifact",{...view.scope,requestId:run.run_id,name:file.name,action:"offline"});
      },
    });
  }
  function showBaseline(setDefault = false) {
    const base = active.baseline;
    const control = get("baseline");
    get("baseline-box").hidden = !base || get("repetitions").checked;
    if (get("baseline-box").hidden) { control.checked = false; return; }
    const recipe = active.recipes.find(item => item.name === get("recipe").value);
    const input = get("input").value;
    const same = ["host","root","script","script_sha256","dataset_output"].every(k => recipe[k] === base.recipe[k]) &&
      JSON.stringify([recipe.environment_lock,recipe.companions,recipe.input_check])===JSON.stringify([base.recipe.environment_lock,base.recipe.companions,base.recipe.input_check]) &&
      base.input === input && recipe.inputs[input] === base.recipe.inputs[input] && /^[a-f0-9]{64}$/.test(base.receipt.input_sha256);
    control.disabled = !same;
    if (setDefault || !same) control.checked = same;
    get("baseline-note").textContent = (control.checked
      ? recipe.environment_lock ? tr("参数不变时复跑基线，也可更改参数进行对照。","Keep parameters to reproduce this run, or change them for a comparison.")
        : tr("请更改参数。远端将核对输入与此基线的一致性。", "Change a parameter. The server will verify that the input matches this baseline.")
      : same ? tr("将作为独立实验运行。", "This will be an independent run.")
        : tr("脚本版本、输入或输出与基线不匹配，只能独立运行。", "The script, input or output differs from the baseline. Only an independent run is available.")) +
      " · " + base.run_id;
  }
  function selectedSeeds() {
    return Array.from(get("seeds").querySelectorAll("input:checked"), el => el.value);
  }
  function updateBudget() {
    const enabled = get("repetitions").checked;
    get("seeds").hidden = !enabled;
    const seed = get("parameters-run").querySelector('[data-parameter="seed"]');
    if (seed) seed.disabled = enabled;
    const count = selectedSeeds().length, seconds = get("timeout").valueAsNumber;
    get("budget").textContent = enabled && Number.isFinite(seconds)
      ? tr(`${count} 次 × 每次 ${seconds} 秒，总预算 ${count * seconds} 秒`, `${count} runs × ${seconds} s, total budget ${count * seconds} s`) : "";
  }
  function requestKey(scope, recipe, input, params, seconds, baselineId, seeds = []) {
    return JSON.stringify([scope.projectPath,scope.sessionId,recipe.name,recipe.host,recipe.root,recipe.script,recipe.script_sha256,
      recipe.dataset_output,recipe.environment_lock,recipe.companions,recipe.input_check,input,recipe.inputs[input],Object.keys(params).sort().map(name => [name,params[name]]),seconds,baselineId,seeds]);
  }
  function reservedRequestId(view, key, seeds) {
    if (!seeds.length) {
      const reserved = view.runs.find(run => !run.receipt && !run.question && !run.replication_id &&
        requestKey(view.scope,run.recipe,run.input,run.params,run.timeout_seconds,run.baseline_id) === key);
      return reserved?.run_id;
    }
    for (const [id, group] of replicateGroups(view.runs)) {
      if (group.length !== seeds.length || group.every(run => run.receipt)) continue;
      // Stored history is newest first. The first submitted seed owns the group ID.
      const ordered = group[0].run_id === id ? group : group.slice().reverse();
      const first = ordered[0];
      if (first.run_id !== id) continue;
      const params = {...first.params};
      delete params.seed;
      const originalSeeds = ordered.map(run => run.params.seed);
      if (requestKey(view.scope, first.recipe, first.input, params, first.timeout_seconds, null, originalSeeds) === key) return id;
    }
  }
  async function start(event) {
    event.preventDefault();
    const view = active;
    const fields = get("run-form").querySelector("fieldset");
    if (!view || !current(view) || fields.disabled) return;
    const params = Object.fromEntries(Array.from(get("parameters-run").querySelectorAll("select"), el => [el.dataset.parameter, el.value]));
    const args = {...view.scope,name:get("recipe").value,input:get("input").value,params,timeoutSeconds:get("timeout").valueAsNumber};
    args.expectedRecipe = view.recipes.find(item => item.name === args.name);
    const seeds = get("repetitions").checked ? selectedSeeds() : [];
    if (get("repetitions").checked && seeds.length < 2) {
      status("run-status", tr("请选择至少两个登记种子。", "Select at least two registered seeds."), true);
      return;
    }
    if (seeds.length) delete params.seed;
    if (view.baseline && get("baseline").checked && !get("baseline").disabled) {
      const old = view.baseline.params;
      if (!args.expectedRecipe.environment_lock && Object.keys(old).length === Object.keys(params).length && Object.entries(params).every(([key,value]) => old[key] === value)) {
        status("run-status", tr("请更改至少一个参数，或取消基线对照以独立运行。", "Change at least one parameter, or clear the baseline option for an independent run."), true);
        return;
      }
      args.baselineId = view.baseline.run_id;
    }
    const recipe = args.expectedRecipe;
    const key = requestKey(view.scope,recipe,args.input,params,args.timeoutSeconds,args.baselineId,seeds);
    const reserved = reservedRequestId(view, key, seeds);
    const requestId = reserved || unconfirmed.get(key) || crypto.randomUUID();
    if (!reserved) unconfirmed.set(key, requestId);
    fields.disabled = true;
    status("run-status", tr("正在提交实验…", "Submitting experiment…"));
    try {
      if (seeds.length) {
        const runs = await invoke("start_experiment_repetitions", {...view.scope, requestId, expectedRecipe:recipe,
          repetitions:{input:args.input, params, seeds, timeout_seconds:args.timeoutSeconds, budget_seconds:args.timeoutSeconds * seeds.length}});
        if (runs.length !== seeds.length || runs.some((run,i) => run.replication_id !== requestId || run.project !== args.projectPath || run.session_id !== args.sessionId || run.params.seed !== seeds[i])) {
          throw Error(tr("复核回执与提交的种子不符。", "The receipts did not match the submitted seeds."));
        }
        unconfirmed.delete(key);
        if (current(view)) {
          showSubmitted(view, runs, tr("已登记复核运行。", "Replicate runs recorded."));
        }
        return;
      }
      const run = await invoke("start_registered_experiment", {...args, requestId});
      if (run.run_id !== requestId || run.project !== args.projectPath || run.session_id !== args.sessionId) throw Error(tr("实验回执与请求不符。", "The receipt did not match the submitted run."));
      if (unconfirmed.get(key) === requestId) unconfirmed.delete(key);
      if (!current(view)) return;
      showSubmitted(view, [run], tr("实验已登记。", "Run recorded."));
    } catch (error) {
      if (current(view)) {
        status("run-status", tr("可用相同参数重试 · ", "Retry with the same settings · ") + error, true);
        get("reload").hidden = false;
      }
    } finally {
      if (current(view)) fields.disabled = false;
    }
  }
  const states = {running:["运行中","Running"],succeeded:["已完成","Succeeded"],failed:["失败","Failed"],timed_out:["已超时","Timed out"]};
  const pending = run => !run.receipt || run.receipt.status === "running";
  const autoRefresh = run => run.receipt?.status === "running" || (run.replication_id && !run.receipt);
  function showSubmitted(view, runs, message) {
    const received = new Map(runs.map(run => [run.run_id, run]));
    for (const id of received.keys()) {
      view.errors.delete(id);
      view.refreshing.delete(id);
      clearTimeout(view.timers.get(id));
      view.timers.delete(id);
    }
    const others = view.runs.filter(run => {
      if (!received.has(run.run_id)) return true;
      // A status read can finish the run before the submission response arrives.
      if (!pending(run)) received.set(run.run_id, run);
      return false;
    });
    view.runs = [...received.values(), ...others];
    explainRerun();
    status("run-status", message);
    renderRuns(view);
    schedule(view);
  }
  function action(css, zh, en, click) {
    const button = node("button", tr(zh, en));
    button.type = "button";
    button.className = css;
    button.onclick = click;
    return button;
  }
  function dataRow(list, label, value) {
    const dd = node("dd", value, true);
    list.append(node("dt", label), dd);
    return dd;
  }
  function scriptPanel(view, run) {
    const id = run.run_id, hash = run.receipt?.script_sha256;
    if (!hash || hash !== run.recipe.script_sha256) {
      view.scriptPanels.delete(id);
      return pending(run) && !hash ? null : node("p", tr(
        "缺少与登记版本一致的脚本摘要，无法核验快照。",
        "The script snapshot cannot be verified without a matching recorded digest."));
    }
    // Polling replaces run rows. Keep an open reader (and its scroll position)
    // only for this dialog, run and measured digest.
    const existing = view.scriptPanels.get(id);
    if (existing?.hash === hash) return existing.panel;
    const panel = scriptReader(view,run.recipe,id);
    view.scriptPanels.set(id, {hash, panel});
    return panel;
  }
  function scriptReader(view,recipe,id = null) {
    const snapshot = id !== null;
    const label = snapshot ? ["查看脚本快照","View script snapshot"] : ["运行前查看登记脚本","Review registered script before running"];
    const panel = node("div", "");
    panel.className = "experiment-script";
    const visible = () => current(view) && (snapshot ? view.scriptPanels.get(id)?.panel === panel : get("preview").contains(panel));
    const status = node("p", "");
    status.setAttribute("role","status");
    const source = node("pre","",true);
    source.className = "experiment-script-source";
    source.id = "experiment-script-" + (id || "preview");
    source.tabIndex = 0;
    source.hidden = true;
    const button = action("experiment-script-toggle",...label, async () => {
      if (!visible()) return;
      if (!source.hidden) {
        source.textContent = "";
        status.textContent = "";
        source.hidden = true;
        button.textContent = tr(...label);
        button.setAttribute("aria-expanded","false");
        return;
      }
      button.disabled = true;
      status.classList.remove("experiment-error");
      status.textContent = snapshot ? tr("正在核验远端运行目录中的脚本…","Verifying the script in the remote run directory…")
        : tr("正在核验登记目录中的脚本…","Verifying the script in the registered directory…");
      try {
        const reply = snapshot
          ? await invoke("experiment_script_snapshot", {...view.scope, requestId:id})
          : await invoke("registered_experiment_script", {...view.scope, expectedRecipe:recipe});
        if (!visible()) return;
        if (!reply || (snapshot && reply.run_id !== id) || reply.sha256 !== recipe.script_sha256 || typeof reply.source !== "string") {
          throw Error(tr("脚本与当前记录不符。","The script does not match the selected record."));
        }
        source.textContent = reply.source;
        source.hidden = false;
        status.textContent = snapshot
          ? tr("快照 SHA-256 与本次回执和登记版本一致。","Snapshot SHA-256 matches the receipt and registered version.")
          : tr("本次读取的脚本与登记的 SHA-256 一致。启动时将再次核验。","Script matches the registered SHA-256. It will be checked again at launch.");
        button.textContent = snapshot ? tr("收起脚本快照","Hide script snapshot") : tr("收起登记脚本","Hide registered script");
        button.setAttribute("aria-expanded","true");
      } catch (error) {
        if (!visible()) return;
        status.textContent = String(error);
        status.classList.add("experiment-error");
        button.textContent = snapshot ? tr("重新核验脚本快照","Retry script verification") : tr("重新核验登记脚本","Retry registered script check");
      } finally {
        button.disabled = false;
      }
    });
    button.setAttribute("aria-expanded","false");
    button.setAttribute("aria-controls",source.id);
    panel.append(button,status,source);
    return panel;
  }
  const stages = {
    claimed:["接收任务","Run claimed"], script_verified:["脚本核验通过","Script verified"],
    input_verified:["输入核验通过","Input verified"], process_started:["启动进程","Process started"],
    process_exited:["进程结束","Process exited"], collecting_outputs:["收集产物","Collecting outputs"],
    succeeded:["运行完成","Succeeded"], failed:["运行失败","Failed"], timed_out:["超时","Timed out"],
    interrupted:["工作进程中断","Worker interrupted"],
  };
  function renderTimeline(row, receipt) {
    if (!receipt) return;
    if (!receipt.timeline?.length) {
      row.append(node("p",tr("此回执未记录运行时间线。","No timeline was recorded for this receipt.")));
      return;
    }
    const timeline = node("ol","");
    timeline.className = "experiment-timeline";
    for (const {stage,at_ms} of receipt.timeline) {
      const item = node("li","");
      const date = new Date(at_ms).toISOString();
      const time = node("time",date.slice(0,-1).replace("T"," "),true);
      time.dateTime = date;
      let text = tr(...stages[stage]);
      if (stage === "process_exited" && Number.isInteger(receipt.exit_code)) {
        const code = receipt.exit_code;
        text += " · " + (code < 0 ? tr("终止信号 ","Signal ") + -code : tr("退出码 ","Exit code ") + code);
      }
      if (["interrupted","failed","timed_out"].includes(stage)) item.className = "experiment-error";
      item.append(time, node("span",text));
      timeline.append(item);
    }
    row.append(node("strong",tr("运行过程 · 远端时间 (UTC)","Run timeline · Host time (UTC)")),timeline);
  }
  function renderLogs(row, receipt) {
    for (const stream of ["stdout","stderr"]) {
      const value = receipt?.[stream + "_tail"];
      const size = receipt?.[stream + "_bytes"];
      const known = Number.isSafeInteger(size);
      if (!known && !value) continue;
      let label = stream + (known ? " · " + size + tr(" 字节"," bytes") : tr(" 末尾"," tail"));
      if (size > 4096) label += tr(" · 仅显示末尾 4 KiB"," · Last 4 KiB only");
      row.append(node("strong",label,true));
      if (value) row.append(node("pre",value,true));
    }
  }
  function replicateGroups(runs) {
    const groups = new Map();
    for (const run of runs) {
      if (!run.replication_id) continue;
      if (!groups.has(run.replication_id)) groups.set(run.replication_id, []);
      groups.get(run.replication_id).push(run);
    }
    return groups;
  }
  function artifactPanel(view,run,file,online) {
    const key = JSON.stringify([run.run_id,file.name,file.sha256,run.recipe.script_sha256,online]);
    if (view.artifactPanels.has(key)) return view.artifactPanels.get(key);
    const panel = node("div","");
    panel.className = "experiment-artifact";
    const result = node("div","");
    result.className = "artifact-preview";
    result.setAttribute("role","status");
    const buttons = [];
    async function read(mode) {
      const visible = () => current(view) && panel.isConnected;
      if (!visible()) return;
      buttons.forEach(btn => btn.disabled = true);
      result.classList.remove("experiment-error");
      result.textContent = tr("正在核验完整文件…","Verifying the entire file…");
      try {
        const item = await invoke("experiment_artifact",{
          ...view.scope,requestId:run.run_id,name:file.name,action:mode
        });
        if (!visible()) return;
        if (item.run_id !== run.run_id || item.name !== file.name || item.sha256 !== file.sha256 ||
            item.script_sha256 !== run.recipe.script_sha256 || item.archived !== (mode !== "verify")) {
          throw Error(tr("文件或脚本与历史记录不符。","The file or script does not match this run."));
        }
        const message = mode === "offline" ? tr("本地归档复核通过","Local archive verified")
          : item.archived ? tr("产物和脚本已核验并归档","Verified and archived output and script")
          : tr("远端产物核验通过","Remote output verified");
        result.replaceChildren(node("strong",message+" · "+item.bytes+" B"));
        const preview = item.preview;
        if (preview.kind === "text") {
          result.append(node("pre",preview.content,true));
          if (preview.truncated) result.append(node("p",tr("仅展示文本开头。","Showing the beginning of the text.")));
        } else if (preview.kind === "image" && /^data:image\/(png|jpeg|gif|webp);base64,/.test(preview.content)) {
          const image = document.createElement("img");
          image.src = preview.content;
          image.alt = file.name;
          result.append(image);
        } else result.append(node("p",tr("此文件无法直接预览。","No inline preview is available.")));
        if (item.archived) {
          const details = node("details","");
          details.append(node("summary",tr("归档脚本","Archived script")+" · "+item.script_sha256),
            node("pre",item.script ?? tr("脚本不是 UTF-8 文本。","The script is not UTF-8 text."),true));
          result.append(details);
        }
        result.append(action("artifact-collapse","收起","Collapse",() => result.replaceChildren()));
      } catch (error) {
        if (!visible()) return;
        result.textContent = String(error);
        result.classList.add("experiment-error");
      } finally {
        buttons.forEach(btn => btn.disabled = false);
      }
    }
    if (online) buttons.push(
      action("artifact-verify","核验并预览","Verify and preview",() => read("verify")),
      action("artifact-freeze","核验并归档至本机","Verify and archive locally",() => read("freeze"))
    );
    buttons.push(action("artifact-offline","离线复核归档","Verify offline archive",() => read("offline")));
    const actions = node("div","");
    actions.className = "experiment-actions";
    actions.append(...buttons);
    panel.append(actions,result);
    view.artifactPanels.set(key,panel);
    return panel;
  }
  function renderRuns(view) {
    const groups = replicateGroups(view.runs);
    const rows = view.runs.map(run => {
      const row = node("article", "");
      row.dataset.runId = run.run_id;
      const recipe = run.recipe, receipt = run.receipt;
      const state = states[receipt?.status] || ["等待远端回执", "Awaiting remote receipt"];
      row.append(node("h4", recipe.name + " · " + tr(...state)));
      if (!receipt) row.append(node("p", tr(
        "尚未确认远端执行情况。刷新仅查询原编号，不会启动计算。",
        "Execution is unconfirmed. Refresh checks the original ID without starting a run.")));
      if (run.replication_id) {
        row.append(node("p", tr("复核组 ", "Replicate group ") + run.replication_id));
        const group = groups.get(run.replication_id);
        if (run === group[0]) {
          const success = group.filter(r => r.receipt?.status === "succeeded");
          const failed = group.filter(r => ["failed", "timed_out"].includes(r.receipt?.status)).length;
          row.append(node("strong", tr(`种子复核共 ${group.length} 次，成功 ${success.length}，失败或超时 ${failed}`,
            `${group.length} replicates, ${success.length} succeeded, ${failed} failed or timed out`)));
          const values = new Map();
          for (const item of success) for (const [name,value] of Object.entries(item.receipt.metrics || {})) {
            if (!values.has(name)) values.set(name, []);
            values.get(name).push(value);
          }
          for (const [name, scores] of values) row.append(node("p", `${name} · ${tr("最小–最大", "min–max")} ${Math.min(...scores)}–${Math.max(...scores)} (n=${scores.length})`, true));
        }
      }
      const data = node("dl", "");
      dataRow(data, tr("运行编号","Run ID"), run.run_id);
      if (run.baseline_id) dataRow(data, tr("对照基线编号","Baseline run ID"), run.baseline_id);
      if (run.expected_input_sha256) dataRow(data,run.baseline_id?tr("基线输入 SHA-256","Baseline input SHA-256"):tr("锁定输入 SHA-256","Pinned input SHA-256"),run.expected_input_sha256);
      const lock=recipe.environment_lock;
      dataRow(data,tr("运行环境","Runtime environment"),lock?.sha256||tr("未锁定","Unlocked"));
      if (receipt?.environment) dataRow(data,tr("实测环境 SHA-256","Measured environment SHA-256"),receipt.environment.sha256);
      if (lock) {
        const details=node("details","");
        details.append(node("summary",tr("环境清单与差异","Environment and differences")));
        const list=node("dl","");
        for(const [k,value] of Object.entries(lock.manifest)) {
          const actual=receipt?.environment?.manifest[k];
          dataRow(list,k,actual!=null && value!==actual ? value+" → "+actual : value);
        }
        for(const [key,path] of Object.entries(recipe.companions||{})) {
          dataRow(list,key,path+" · "+lock.companions[key]);
          const file=receipt?.companions?.[key];
          if (file) dataRow(list,tr("快照","Snapshot"),file.path+" · "+file.sha256);
        }
        details.append(list);
        row.append(details);
      }
      dataRow(data, tr("脚本","Script"), recipe.host + " · " + recipe.root + "/" + recipe.script);
      dataRow(data, tr("输入","Input"), run.input + " · " + recipe.inputs[run.input]);
      if (recipe.dataset_output && receipt?.status !== "succeeded") dataRow(data,tr("预期输出数据集","Expected dataset"),recipe.dataset_output);
      for (const [key,val] of Object.entries(run.params)) dataRow(data,key,val);
      dataRow(data,tr("超时（秒）","Timeout (s)"),run.timeout_seconds);
      if (receipt?.run_dir) dataRow(data,tr("输出目录","Run directory"),receipt.run_dir);
      dataRow(data,tr("注册脚本 SHA-256","Registered script SHA-256"),recipe.script_sha256);
      if (receipt?.script_sha256) dataRow(data,tr("实测脚本 SHA-256","Measured script SHA-256"),receipt.script_sha256);
      if (receipt?.input_sha256) dataRow(data,tr("输入 SHA-256","Input SHA-256"),receipt.input_sha256);
      row.append(data);
      if (recipe.input_check) showChecks(row,recipe.input_check,receipt || null);
      const script = scriptPanel(view, run);
      if (script) row.append(script);
      if (!lock) {
        if (!view.packagePanels.has(run.run_id)) view.packagePanels.set(run.run_id,
          window.KagentExperimentPackages.panel(view.scope,recipe,run.run_id,() => current(view)));
        row.append(view.packagePanels.get(run.run_id));
      }
      renderTimeline(row,receipt);
      if (receipt && Object.keys(receipt.metrics || {}).length) {
        row.append(node("strong",tr("实测指标","Measured metrics")));
        const metrics = node("dl","");
        for (const [key,value] of Object.entries(receipt.metrics)) dataRow(metrics,key,value).dataset.metric = key;
        row.append(metrics);
      }
      if (receipt?.artifacts?.length) {
        row.append(node("strong",tr("产物及 SHA-256","Artifacts and SHA-256")));
        row.append(node("p",tr("按历史回执重算 SHA-256。归档包含运行脚本，单文件上限 16 MiB，清空会话时一并移除。",
          "Recheck SHA-256 against the receipt. Archives include the run script, allow 16 MiB per file and are removed when the chat is cleared.")));
        const online = window.KagentFleet.nodes().some(host => !host.local && host.host === recipe.host);
        for (const file of receipt.artifacts) {
          const safe = receipt.run_dir?.startsWith("/") && file.name?.split("/").every(part => part && part !== "." && part !== "..");
          const path = safe ? receipt.run_dir.replace(/\/$/,"") + "/" + file.name : file.name;
          const fileRow = node("div","");
          fileRow.className = "experiment-actions";
          if (receipt.status === "succeeded" && file.name === recipe.dataset_output) fileRow.append(node("strong",tr("已核验输出数据集","Verified output dataset")));
          fileRow.append(node("code",path + " · " + file.sha256,true));
          if (safe && online) {
            fileRow.append(action("experiment-file","查看当前文件（未重新校验）","View current file (not reverified)",() => {
              if (current(view) && window.KagentFiles.openFile(path,recipe.host)) dialog.close();
            }));
          }
          row.append(fileRow);
          if (safe && receipt.status === "succeeded") row.append(artifactPanel(view,run,file,online));
        }
      }
      renderLogs(row,receipt);
      const error = view.errors.get(run.run_id);
      if (receipt?.error || error) row.append(node("pre",[receipt?.error,error?.message].filter(Boolean).join("\n"),true));
      if (error && autoRefresh(run) && !view.refreshing.has(run.run_id)) {
        const seconds = error.delay / 1000;
        row.append(node("p",tr(`${seconds} 秒后自动查询，也可立即刷新。`, `Checking again in ${seconds} s. You can also refresh now.`)));
      }
      const actions = node("div","");
      actions.className = "experiment-actions";
      if (pending(run)) {
        const refresh = action("experiment-refresh","刷新运行状态","Refresh run status",() => refreshRun(view,run.run_id));
        refresh.disabled = view.refreshing.has(run.run_id);
        actions.append(refresh);
      }
      const registered = view.recipes.find(item => item.name === recipe.name);
      if (registered) actions.append(action("experiment-repeat","调整参数再运行","Adjust settings and rerun",() => {
        get("recipe").value = recipe.name;
        chooseRecipe(run);
        get("recipe").focus();
      }));
      row.append(actions);
      return row;
    });
    if (!rows.length) rows.push(node("p",tr("本会话尚无实验运行。","No runs in this chat.")));
    get("runs").replaceChildren(...rows);
  }
  async function refreshRun(view, id) {
    if (!current(view) || view.refreshing.has(id)) return;
    clearTimeout(view.timers.get(id));
    view.timers.delete(id);
    const token = Symbol();
    view.refreshing.set(id, token);
    const latest = () => current(view) && view.refreshing.get(id) === token;
    renderRuns(view);
    try {
      const run = await invoke("refresh_registered_experiment", {...view.scope, requestId:id});
      if (!latest()) return;
      if (run.run_id !== id || run.project !== view.scope.projectPath || run.session_id !== view.scope.sessionId) throw Error(tr("实验回执与请求不符。","The receipt did not match the requested run."));
      view.errors.delete(id);
      view.runs = view.runs.map(item => item.run_id === id ? run : item);
      explainRerun();
    } catch (error) {
      if (latest()) {
        const delay = Math.min((view.errors.get(id)?.delay || pollInterval) * 2, maxRetryDelay);
        view.errors.set(id,{message:String(error), delay});
      }
    } finally {
      if (latest()) {
        view.refreshing.delete(id);
        renderRuns(view);
        schedule(view);
      }
    }
  }
  function schedule(view) {
    const pendingIds = new Set(view.runs.filter(autoRefresh).map(run => run.run_id));
    for (const [id,timer] of view.timers) if (!pendingIds.has(id)) {
      clearTimeout(timer);
      view.timers.delete(id);
    }
    for (const id of pendingIds) if (!view.timers.has(id) && !view.refreshing.has(id)) {
      const delay = view.errors.get(id)?.delay || pollInterval;
      view.timers.set(id, setTimeout(() => void refreshRun(view,id), delay));
    }
  }
  function openExperiments(focusRun, expected) {
    sync();
    const here = scope();
    if (entry.hidden || (expected && (expected.projectPath !== here.projectPath || expected.sessionId !== here.sessionId))) return;
    clearForm();
    active = {scope:here, focusRun, recipes:[],runs:[],errors:new Map(),refreshing:new Map(),timers:new Map(),scriptPanels:new Map(),
      artifactPanels:new Map(),packagePanels:new Map()};
    refreshHosts();
    dialog.showModal();
    void load(active);
  }
  entry.onclick = () => openExperiments(null, null);
  async function startComparison(expected,matrixSha,samplesSha,studyId,requestId,voiceId){
    const here=scope();
    if (!here.projectPath || !Number.isSafeInteger(here.sessionId) ||
        here.projectPath!==expected.projectPath || here.sessionId!==expected.sessionId) {
      throw Error(tr("会话已切换。","Conversation changed."));
    }
    const run=await invoke("start_matched_comparison",{...here,matrixSha,samplesSha,studyId,requestId,voiceId});
    if (run.run_id!==requestId || run.project!==here.projectPath || run.session_id!==here.sessionId ||
        run.recipe.environment_lock?.inputs?.[run.input]!==matrixSha ||
        run.recipe.environment_lock?.companions?.samples!==samplesSha) {
      throw Error(tr("比较回执与输入或会话不一致。","Comparison receipt does not match this chat or its inputs."));
    }
    return run;
  }
  window.KagentExperiments = {showRun:openExperiments,startComparison};
  get("register-toggle").onclick = () => {
    const form = get("registration");
    form.hidden = !form.hidden;
    get("register-toggle").setAttribute("aria-expanded", String(!form.hidden));
    if (!form.hidden) get("name").focus();
  };
  for (const id of ["host","root","script"]) get(id).addEventListener("input", invalidateHash);
  get("inspect").onclick = inspect;
  const readChecks = checkEditor();
  get("registration").onsubmit = save;
  get("run-form").onsubmit = start;
  get("recipe").onchange = () => chooseRecipe();
  get("baseline").onchange = () => showBaseline();
  get("input").onchange = () => showBaseline();
  get("repetitions").onchange = () => { updateBudget(); showBaseline(); };
  get("seeds").onchange = updateBudget;
  get("timeout").addEventListener("input", updateBudget);
  get("timeout").addEventListener("input", () => explainRerun());
  for (const id of ["input","parameters-run","seeds","repetitions"]) {
    get(id).addEventListener("change", () => explainRerun());
  }
  get("reload").onclick = () => { if (active) void load(active); };
  dialog.addEventListener("close", sync);
  for (const event of ["kagent:chat-session-changed","kagent:project-opened","kagent:workspace-left","kagent:chat-context-updated"]) {
    document.addEventListener(event, sync);
  }
  document.addEventListener("kagent:fleet-updated", () => { if (dialog.open) refreshHosts(); });
  sync();
})();
