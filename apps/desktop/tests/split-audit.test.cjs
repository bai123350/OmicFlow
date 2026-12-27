const {test}=require("node:test");
const assert=require("node:assert/strict");
const {audit}=require("../ui/features/professional/split-audit.js");

const split="sample_id,split\ns1,train\ns2,test\n";
const manifest='sample_id,entity_id\ns2,"G,1"\ns1,"G,1"\n';
const entity={mode:"entity"};
const future={mode:"future",unit:"rows",minimum:2};
function series(first=6) {
  const stamp=n=>"2026-01-0"+n+"T00:00:00Z";
  const ids=[1,2,3,4,5,6];
  return [
    "sample_id,split\n"+ids.map(i=>i+","+(i<=3?"train":i<first?"gap":"test")).join("\n"),
    "sample_id,entity_id,event_time,feature_time\n"+ids.map(i=>[i,"G",stamp(i),stamp(i)].join(",")).reverse().join("\n"),
  ];
}
test("unique keys do not guarantee disjoint entities",()=>{
  const [r]=audit(split,manifest,entity);
  assert.deepEqual([r.repeated,r.overlap,r.status,r.issues],[0,1,"fail",["overlap"]]);
  assert.equal(audit(split,manifest.replace('"G,1"',"G2"),entity)[0].status,"pass");
});
test("multi-fold keys, duplicates, missing columns, incomplete maps and empty folds",()=>{
  const multi="sample_id,split,fold\ns1,train,1\ns2,test,1\ns2,train,2\ns1,test,2";
  assert.deepEqual(audit(multi,manifest,entity).map(r=>r.repeated),[0,0]);
  assert.equal(audit(split+"s2,test",manifest,entity)[0].repeated,1);
  assert.throws(()=>audit(split,manifest.replace("entity_id","missing"),entity),/entity/);
  assert.throws(()=>audit(multi.replace("train,1","train,"),manifest,entity),/empty/);
  assert.equal(audit(split.replace(",test",",train"),manifest,entity)[0].status,"pending");
  const bad="sample_id,split,entity_id\ns1,train,G1\ns2,test,G2";
  assert.ok(audit(bad,manifest,entity)[0].issues.includes("mismatch"));
  assert.ok(audit(split.replace("s1","s3"),manifest,entity)[0].issues.includes("mismatch"));
});
test("time audit counts only actual intervening rows",()=>{
  assert.deepEqual(audit(...series(5),future)[0].issues,["gap"]);
  assert.equal(audit(...series(6),future)[0].status,"pass");
  assert.throws(()=>audit(...series(),{...future,minimum:-1}),/config/);
});
test("elapsed day audit uses UTC and requires valid timestamp offsets",()=>{
  const [s,m]=series();
  const days={...future,unit:"days",minimum:3};
  assert.equal(audit(s,m,days)[0].status,"pass");
  const shifted=m.replaceAll("06T00:00:00Z","06T00:00:00+01:00");
  assert.deepEqual(audit(s,shifted,days)[0].issues,["gap"]);
  for(const invalid of ["06T00:00:00","06T00:00:00-00:00","32T00:00:00Z"])
    assert.deepEqual(audit(s,m.replace("06T00:00:00Z",invalid),days)[0].issues,["clock"]);
});
test("forecast rejects future features, unseen entities and inverted training windows",()=>{
  const [s,m]=series();
  assert.deepEqual(audit(s,m.replace("Z,2026-01-06","Z,2026-01-07"),future)[0].issues,["feature"]);
  assert.deepEqual(audit(s,m.replace("6,G,","6,H,"),future)[0].issues,["unseen"]);
  assert.deepEqual(audit(s,m.replaceAll("01-06","01-02"),future)[0].issues,["order"]);
});
