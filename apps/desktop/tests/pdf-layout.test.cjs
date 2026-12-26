const {test}=require("node:test");
const assert=require("node:assert/strict");
require("../ui/features/professional/pdf-layout.js");
const {lines,tables,supports}=globalThis.OmicFlowPdfLayout;

function text(...items) {
  const boxes=items.map(([str,x,width])=>({str,width,transform:[12,0,0,12,x,30]}));
  return lines(boxes,{width:600,height:800,scale:1},1,(_,matrix)=>matrix)[0].text;
}

test("PDF text keeps explicit spaces and distinguishes a negative measurement from its magnitude",()=>{
  assert.equal(text(["12 ",12,18],["34",30,12]),"12 34");
  assert.equal(text(["12",12,18],[" 34",30,12]),"12 34");
  assert.equal(text(["12",12,18],[" ",30,0],["34",30,12]),"12 34");
  assert.equal(text(["1",12,6],["2",18,6]),"12");
  for(const sign of ["-","−","+"]) {
    const joined=text([sign,10,5],["2.5",17,16]);
    assert.equal(joined,sign+"2.5");
    assert.equal(supports(joined,sign+"2.5"),true);
    assert.equal(supports(joined,"2.5"),false);
    assert.equal(supports(sign+" 2.5","2.5"),false);
  }
});

test("PDF pins require a complete raw measurement, even when the same digits recur",()=>{
  for(const raw of ["2","5","−1.5","-3","1e-3","12","3.5",""]) {
    assert.equal(supports("A 12,500 B −1.5e-3 C +3.5",raw),false,raw);
  }
  assert.equal(supports("A 12,500 B −1.5e-3 C +3.5","−1.5e-3"),true);
  assert.equal(supports("A 12 B 2","2"),true);
  assert.equal(supports("A 12 B 2","A 12"),true);
  assert.equal(supports("x".repeat(1600)+"2","2"),false);
});

function row(page,...values) {
  return {page,text:values.join(" "),columns:values.map((text,i)=>({text,bounds:[i*100000]})),kind:"text"};
}

test("an unheaded page keeps its first measurement and later repeated headers remain separate",()=>{
  const input=[
    row(1,"Site","Mass [kg]"),row(1,"A","3"),
    row(2,"B","−4"),row(2,"C","5"),
    row(3,"Site","Mass [kg]"),row(3,"D","6"),row(3,"Note: measured")
  ];
  const result=tables(input);
  assert.equal(result.length,1);
  assert.deepEqual(result[0].rows.map(r=>r.text),["A 3","B −4","C 5","D 6"]);
  assert.equal(result[0].repeated.length,1);
  assert.equal(result[0].footnotes.length,1);
});

test("data separated by a footer or a skipped page is not promoted to a header",()=>{
  for(const nextPage of [2,3]) {
    const sequence=[row(1,"Site","Mass [kg]"),row(1,"A","3")];
    if(nextPage===2)sequence.push(row(1,"Note: ends here"));
    const first=row(nextPage,"B","4");
    const result=tables([...sequence,first,row(nextPage,"C","5")]);
    assert.equal(first.kind,"text");
    assert.equal(result.length,1);
    assert.equal(result[0].rows.length,1);
  }
});

test("repeated values resolve context by original coordinates after OCR",()=>{
  const layout=globalThis.OmicFlowPdfLayout;
  const recognized=layout.ocrLines({language:"en-US",engine:"Windows.Media.Ocr/123",
    words:[{text:"B",x:0,y:100,width:15,height:10},{text:"12",x:100,y:100,width:14,height:10}]},1000,500,2);
  const lines=[row(1,"Table 1"),row(1,"Site","Mass [kg]"),row(1,"B","12"),
    row(2,"Table 2"),row(2,"Site","Time [s]"),...recognized,row(2,"Note: mean")];
  const data=tables(lines);
  assert.equal(data.length,2);
  assert.equal(recognized[0].text,"B 12");
  assert.deepEqual(recognized[0].bounds,[0,200000,114000,220000]);
  assert.deepEqual(layout.context(data,recognized[0]).map(r=>r.text),["Table 2","Site Time [s]","Note: mean"]);
});
