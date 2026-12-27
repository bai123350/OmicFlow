const {test}=require("node:test");
const assert=require("node:assert/strict");
const {build,preview}=require("../ui/features/professional/impact.js");

function sample(){
  const versions=["A","B"].map((id,i)=>({
    id:i+1,origin:id,digest:String(i+1).repeat(64),kind:"analysis",
    data:{
      recipe:{host:"host",root:"/work",script:id+".py",script_sha256:id.repeat(64),name:id},
      receipt:{status:"succeeded",input_sha256:"c".repeat(64),script_sha256:id.repeat(64),
        artifacts:[{name:"same.png",sha256:"d".repeat(64)}]}
    }
  }));
  const sources=versions.map(v=>({kind:"analysis",url:"",label:"same.png",digest:v.digest,version:v.id,
    locator:v.origin+"/same.png SHA-256 "+"d".repeat(64)}));
  const section={heading:"C",text:"Summary",citations:[],displays:sources.map((source,i)=>({kind:"figure",caption:"Figure "+(i+1),source}))};
  return {versions,paper:{sources,current:{revision:8,draft:{sections:[section]}}}};
}

test("script identity narrows the path to one display, shared input reaches both",()=>{
  const {versions,paper}=sample();
  const g=build(versions,paper);
  const [script]=[...g.changes.values()].filter(c=>c.kind==="script");
  const byScript=preview(g,"s0",script.id);
  assert.deepEqual(byScript.map(r=>[r.id,r.state]),[
    ["v1","direct"],["v2","retain"],["s0d0","indirect"],["s0d1","retain"],["s0","indirect"]
  ]);
  const byInput=preview(g,"s0","input:"+"c".repeat(64));
  assert.deepEqual(byInput.map(r=>r.state),["direct","direct","indirect","indirect","indirect"]);
  assert.equal(byInput.at(-1).via.length,2);
  const byText=preview(g,"s0","text:s0");
  assert.deepEqual(byText.map(r=>r.state),["retain","retain","retain","retain","text"]);
});

test("forged artifact names, modified digests and manual notes never create edges",()=>{
  for(const alter of [{locator:"B/same.png SHA-256 "+"d".repeat(64)},{digest:"0".repeat(64)},{kind:"manual"}]){
    const {versions,paper}=sample();
    const section=paper.current.draft.sections[0];
    section.displays[0].source={...section.displays[0].source,...alter};
    const g=build(versions,paper);
    const rows=preview(g,"s0","v1");
    assert.equal(rows.some(r=>r.id==="v1"||r.state==="indirect"),false);
    assert.equal(rows.find(r=>r.id==="s0d0").state,alter.kind?"unlinked":"missing");
  }
});

test("history targets bind exact prior digests and propagate gaps",()=>{
  const {versions,paper}=sample();
  versions.push({id:3,digest:"a".repeat(64),kind:"validation",data:{evidence:[{version:1,digest:versions[0].digest}]}});
  versions.push({id:4,digest:"b".repeat(64),kind:"briefing",data:{evidence:[{version:3,digest:versions[2].digest}]}});
  assert.deepEqual(preview(build(versions,paper),"v4","v1").map(r=>r.state),["direct","indirect","indirect"]);
  versions[2].data.evidence[0].digest="0".repeat(64);
  assert.deepEqual(preview(build(versions,paper),"v4","v1").map(r=>r.state),["missing","missing"]);
});

test("unreadable bindings do not cause automatic substitution by a later matching name",()=>{
  const {versions,paper}=sample();
  versions[0].data.hidden=true;
  const g=build(versions,paper);
  const result=preview(g,"s0","v2");
  assert.equal(result.at(-1).incomplete,true);
  assert.equal(result.find(r=>r.id==="s0d0").state,"missing");
  assert.equal(result.at(-1).state,"indirect");
});
