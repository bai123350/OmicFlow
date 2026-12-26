const {test}=require("node:test");
const assert=require("node:assert/strict");
const {compare}=require("../ui/features/research-sidebar/experiment-diff.js");

function fixture(){
  const recipe={name:"analysis",script_sha256:"v1",inputs:{raw:"a.csv"},
    companions:{labels:"labels.csv"},environment_lock:{sha256:"env",inputs:{raw:"input"},companions:{labels:"labels"}}};
  const run={recipe,input:"raw",params:{method:"mean",seed:"3"},timeout_seconds:60,
    receipt:{status:"succeeded",script_sha256:"v1",input_sha256:"input",environment:{sha256:"env"}}};
  return [run,{recipe:structuredClone(recipe),input:"raw",params:{...run.params},seconds:60}];
}
const diff=(rows,state)=>rows.filter(r=>r.state===state).map(r=>r.name);

test("experiment diff isolates a parameter and detects input remapping even with identical bytes",()=>{
  const [run,next]=fixture();
  next.params.method="median";
  assert.deepEqual(diff(compare(run,next),"changed"),["params.method"]);
  next.recipe.inputs.raw="renamed.csv";
  assert.deepEqual(diff(compare(run,next),"changed"),["input.path","params.method"]);
  next.recipe.environment_lock.companions.labels="replacement";
  assert.ok(diff(compare(run,next),"changed").includes("companion.sha256.labels"));
});
test("receipt and environment gaps are not reported as matches",()=>{
  const [run,next]=fixture();
  delete run.receipt.input_sha256;
  delete run.receipt.environment;
  assert.deepEqual(diff(compare(run,next),"unknown"),["input.sha256","environment.sha256"]);
  next.params.seed=["3","4"];
  assert.deepEqual(diff(compare(run,next),"changed"),["params.seed"]);
});
