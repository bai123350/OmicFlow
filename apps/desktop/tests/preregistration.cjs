module.exports = async function preregistration() {
  const project = {name:"气温调查", path:"C:\\temperature"};
  const original = window.__TAURI__.core.invoke;
  const plans = [], starts = [];
  const recipe = {name:"temperature", host:"lab", script:"compare.py", script_sha256:"a".repeat(64),
    inputs:{year1:"1.csv", year2:"2.csv"}, parameters:{mode:["mean","max"]}, max_seconds:60};
  window.__TAURI__.core.invoke = async (name,args) => {
    if (name === "experiment_recipes") return [recipe];
    if (args?.projectPath === project.path && args?.sessionId === 1) {
      if (name === "research_protocols") return structuredClone(plans);
      if (name === "register_research_protocol") {
        plans.unshift({sequence:plans.length+1,run_id:"trial"+plans.length,body:args.body,created:2000,
          state:"reserved",digest:"b".repeat(64),values:[]});
        return plans[0];
      }
      if (name === "start_registered_experiment") {
        starts.push(args);
        Object.assign(plans[0],{state:"within",values:[0.1],input_sha256:"a".repeat(64)});
        return {};
      }
    }
    return original(name,args);
  };
  const find = s => document.querySelector('[data-page="preregistration"] '+s);
  const waitFor = async (selector) => {
    for (let n=0;n<80;n++) {
      if (find(selector)) return find(selector);
      await new Promise(resolve => setTimeout(resolve,25));
    }
    throw Error("Missing control "+selector);
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await window.KagentChat.selectSession(1,1);
    window.OmicFlowLab.open("preregistration");
    await waitFor('[name="title"]');
    for (const [key,value] of Object.entries({title:"<img src=x>",controls:"annual",metric:"diff",unit:"°C",target:0,tolerance:0.1})) {
      find('[name="'+key+'"]').value=value;
    }
    find('[data-action="lock"]').click();
    const run = await waitFor('[data-action="start"]:enabled');
    if (starts.length || plans[0].body.metrics[0].target!==0 || plans[0].body.params.mode!=="mean" || find("img"))
      throw Error("Lock must be append-only, inert and text-only");
    run.click();
    const compare=await waitFor('[data-action="independent"]:enabled');
    if (starts.length!==1 || starts[0].requestId!=="trial0" || starts[0].expectedRecipe.script_sha256!==recipe.script_sha256)
      throw Error("Explicit dispatch must bind the reserved ID and expected recipe");
    compare.click();
    await waitFor('[data-kind="independent"]');
    if (plans[0].body.baseline_id!=="trial0" || plans[0].body.input!=="year2" || starts.length!==1)
      throw Error("Validation must reserve a fresh ID and alternate input without dispatch");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error) {
    await fetch("/report",{method:"POST",body:String(error.stack||error)});
  }
};
