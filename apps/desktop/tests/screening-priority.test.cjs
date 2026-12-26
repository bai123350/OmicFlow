"use strict";
const assert=require("node:assert/strict");
const {test}=require("node:test");
require("../ui/features/professional/screening-priority.js");
const priority=globalThis.OmicFlowScreeningPriority;
const paper=(id,title,decision="pending",extra={})=>Object.freeze({id,title,decision,sources:[],...extra});
const ids=rows=>rows.map(p=>p.id);

test("priority only permutes eligible pending rows and reacts to changed decisions",()=>{
  const rows=Object.freeze([
    paper(1,"shore"),paper(2,"forest","include"),paper(3,"forest","review"),
    paper(4,"forest","pending",{blocked:true}),paper(5,"shore","exclude"),
    paper(6,"forest"),paper(7,"forest"),paper(8,"plain")
  ]);
  assert.deepEqual(ids(priority(rows).rank()),[6,2,3,4,5,7,8,1]);
  const corrected=rows.map(p=>p.id===2?paper(2,"forest","exclude"):p.id===5?paper(5,"shore","include"):p);
  assert.deepEqual(ids(priority(corrected).rank()),[1,2,3,4,5,8,6,7]);
  assert.deepEqual(ids(rows),[1,2,3,4,5,6,7,8]);
});

test("cold start ignores suggestions, past decisions, review and flagged rows",()=>{
  const rows=[paper(1,"west","pending",{suggestion:"exclude"}),paper(2,"east","pending",{history:[{decision:"include"}]}),
    paper(3,"east","include",{blocked:true}),paper(4,"west","review")];
  const model=priority(rows);
  assert.deepEqual(model.rank(),rows);
  assert.deepEqual(model.replay(),[]);
});

test("ranking uses valid excerpts, Han bigrams and alphanumeric words",()=>{
  const rows=[
    paper(1,"湖泊水质 IL6","include"),
    paper(2,"IL7","pending",{sources:[{blocked:true,text:"水质 IL6"}]}),
    paper(3,"IL6"),paper(4,"湖泊","pending",{sources:[{text:"水质 il6"}]})
  ];
  assert.deepEqual(ids(priority(rows).rank()),[1,4,3,2]);
});

test("replay starts blind and reveals only the next selected record",()=>{
  const rows=[paper(1,"forest","include"),paper(2,"shore","exclude"),paper(3,"forest","include"),
    paper(4,"shore","exclude"),paper(5,"shore"),paper(6,"forest")];
  const model=priority(rows);
  model.rank();
  assert.deepEqual(model.replay(),[
    {read:1,baseline:1,found:1},{read:2,baseline:1,found:2},
    {read:3,baseline:2,found:2},{read:4,baseline:2,found:2},
  ]);
  // Future labels contradict text similarity. A model trained on the whole
  // round could see this, but at step two it must still pick the forest paper.
  const changed=[rows[0],paper(2,"shore","include"),paper(3,"forest","exclude"),rows[3]];
  assert.deepEqual(priority(changed).replay()[1],{read:2,baseline:2,found:1});
  assert.deepEqual(model.replay(),priority(rows).replay());
});

test("replay compares the same first-50 budget and ignores ambiguous labels",()=>{
  const rows=[paper(0,"forest","review"),paper(-1,"forest","include",{blocked:true}),
    ...Array.from({length:100},(_,i)=>i%2?paper(i,"shore","exclude"):paper(i,"forest","include"))];
  const trial=priority(rows).replay();
  assert.equal(trial.length,50);
  assert.deepEqual(trial.at(-1),{read:50,baseline:25,found:50});
});
