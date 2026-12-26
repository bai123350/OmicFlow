const test=require("node:test");
const assert=require("node:assert/strict");
require("../ui/features/professional/pareto.js");
const {compare}=globalThis.OmicFlowPareto;
const row=(id,error,seconds)=>({id,allowed:true,state:"succeeded",metrics:{error,seconds}});
const objectives=[{key:"error",minimize:true},{key:"seconds",minimize:true}];
const rows=[row("A",.10,80),row("B",.12,40),row("C",.15,90)];
test("Pareto frontier keeps trade-offs, exact ties and all dominating IDs",()=>{
  const result=compare([...rows,row("D",.10,80)],objectives);
  assert.deepEqual(result.map(r=>r.dominatedBy),[[],[],["A","B","D"],[]]);
  assert.deepEqual(compare(rows,[{key:"error",minimize:false},objectives[1]]).map(r=>r.dominatedBy),[["B"],[],[]]);
});
test("infeasible or incomplete trials never dominate a feasible run",()=>{
  const data=[...rows,row("missing",.01,null),{...row("broken",0,1),state:"failed"},{...row("flag",0,1),allowed:false}];
  const result=compare(data,[objectives[0],{...objectives[1],limit:40}]);
  assert.deepEqual(result.map(x=>x.reason),["limit",null,"limit","missing","unfinished","review"]);
  assert.deepEqual(result[1].dominatedBy,[]);
  assert.throws(()=>compare(rows,[objectives[0],objectives[0]]));
});
