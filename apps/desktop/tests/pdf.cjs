module.exports = async function pdfEvidence(native=false) {
  const check=(value,error)=>{if(!value) throw Error(error);};
  function sample(change="",scan=false) {
    const page=n=>"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 400] /Resources << /Font << /F1 5 0 R >> >> /Contents "+n+" 0 R >>";
    const content=(site,value)=>{
      if(scan&&site==="B") {
        const body="10 50 80 20 re f\n";
        return "<< /Length "+body.length+" >>\nstream\n"+body+"endstream";
      }
      const cell=(x,y,s)=>"BT /F1 12 Tf "+x+" "+y+" Td ("+s+") Tj ET\n";
      const body=(site==="A"?cell(20,340,"Table 1. Mass"):"")+cell(20,300,"Group")+cell(200,300,"Weight [kg]")+
        cell(20,270,site)+cell(200,270,value)+(site==="B"?cell(20,240,"Note: after treatment"):"");
      return "<< /Length "+body.length+" >>\nstream\n"+body+"endstream";
    };
    const objects=["<< /Type /Catalog /Pages 2 0 R >>","<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
      page(6),page(7),"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",content("A","12"),content("B",change||"-2.5")];
    let file="%PDF-1.4\n",xref="xref\n0 8\n0000000000 65535 f \n";
    objects.forEach((o,i)=>{xref+=String(file.length).padStart(10,"0")+" 00000 n \n";file+=(i+1)+" 0 obj\n"+o+"\nendobj\n";});
    return new File([file+xref+"trailer\n<< /Size 8 /Root 1 0 R >>\nstartxref\n"+file.length+"\n%%EOF\n"],"sample.pdf",{type:"application/pdf"});
  }
  const load=(root,f)=>{
    const dt=new DataTransfer();dt.items.add(f);
    const input=root.querySelector('[name="pdf"]');
    input.files=dt.files;input.dispatchEvent(new Event("change"));
  };
  async function wait(fn,root) {
    for(let i=0;i<250;i++) {
      if(fn()) return;
      await new Promise(resolve=>setTimeout(resolve,25));
    }
    throw Error(root.textContent.slice(0,600));
  }
  try {
    if(native!==true) {
      await projectDocument();
      window.KagentNavigation.openWorkspace({name:"Samples",path:"C:\\Samples"});
      await window.KagentChat.selectSession(1,1);
    }
    window.OmicFlowLab.open("pdf");
    const root=document.querySelector('[data-page="pdf"]');
    load(root,sample());
    await wait(()=>root.querySelector("canvas"),root);
    const search=root.querySelector('[type="search"]');
    search.value="-2";search.dispatchEvent(new Event("input"));
    const row=root.querySelector('.pdf-results button');
    check(row.line.kind==="row"&&row.line.page===2,"second page line missing");
    row.click();
    await wait(()=>row.getAttribute("aria-pressed")==="true",root);
    check(root.querySelector(".pdf-related [data-kind=header]")?.textContent.includes("[kg]")&&
      root.querySelector(".pdf-related [data-kind=footnote]")?.textContent.includes("after treatment"),"missing table context");
    let json;
    const create=URL.createObjectURL;
    URL.createObjectURL=blob=>{json=blob;return create(blob);};
    const click=HTMLAnchorElement.prototype.click;
    HTMLAnchorElement.prototype.click=()=>{};
    root.querySelector(".lab-row button:last-child").click();
    URL.createObjectURL=create;HTMLAnchorElement.prototype.click=click;
    const {sha256,tables}=JSON.parse(await json.text());
    const t=tables[0];
    check(tables.length===1&&t.rows.length===2&&t.repeated.length===1&&t.caption.text.includes("Mass")&&
      t.footnotes[0].page===2&&t.header.text.includes("[kg]")&&t.rows[1].columns[1].text==="-2.5","bad table");
    const saved={sha256,...row.line};
    const box=document.createElement("div");
    const controller=new AbortController();
    window.OmicFlowPdf.viewer(box,{signal:controller.signal,tr:zh=>zh},saved);
    load(box,sample());
    await wait(()=>box.querySelector("canvas"),box);
    check(box.querySelector('[type="number"]').value==="2"&&box.querySelector('[aria-pressed=true]'),"locator failed");
    load(box,sample("-2.6"));
    await wait(()=>box.querySelector(".lab-error"),box);
    check(!box.querySelector("canvas")&&box.textContent.includes("指纹"),"changed document was still trusted");
    controller.abort();
    const scanBox=document.createElement("div"),scanCtx=new AbortController(),scanRaw=document.createElement("input");
    scanRaw.value="12";
    let recognized=0,scanPin;
    const invoke=async(name,args)=>{
      if(name==="pdf_ocr_languages") return ["en-US"];
      check(name==="pdf_recognize_page"&&args.language==="en-US"&&atob(args.pixels).length===args.width*args.height,
        "bad OCR page transfer");
      recognized++;
      return {engine:"Windows.Media.Ocr/123",language:"en-US",words:[{text:"12",x:20,y:60,width:40,height:24}]};
    };
    const context={tr:zh=>zh,signal:scanCtx.signal,invoke};
    window.OmicFlowPdf.viewer(scanBox,context,null,{raw:scanRaw,apply:x=>{scanPin=x;}});
    load(scanBox,sample("",true));
    await wait(()=>scanBox.querySelector("canvas"),scanBox);
    const ocr=scanBox.querySelector("[data-action=ocr]");
    check(ocr.closest(".lab-stack").hidden&&!recognized,"unexpected OCR on a text page");
    const n=scanBox.querySelector('[type="number"]');
    n.value=2;n.dispatchEvent(new Event("change"));
    await wait(()=>!ocr.disabled&&scanBox.querySelector("canvas"),scanBox);
    check(!recognized,"OCR requires explicit action");
    ocr.click();
    await wait(()=>scanBox.querySelector(".pdf-results button")?.line?.ocr,scanBox);
    const hit=scanBox.querySelector(".pdf-results button");
    hit.click();
    await wait(()=>hit.getAttribute("aria-pressed")==="true",scanBox);
    const attachScan=scanBox.querySelector(".pdf-grid .lab-stack > button");
    check(attachScan.disabled,"unreviewed OCR can be pinned");
    const confirm=scanBox.querySelector(".pdf-grid .lab-stack > label input");
    confirm.checked=true;confirm.dispatchEvent(new Event("change"));
    attachScan.click();
    check(scanPin?.page===2&&scanPin.ocr.language==="en-US"&&recognized===1,"OCR locator not pinned");
    const revisit=document.createElement("div");
    window.OmicFlowPdf.viewer(revisit,context,scanPin);
    load(revisit,sample("",true));
    await wait(()=>revisit.querySelector("canvas")&&!revisit.querySelector("[data-action=ocr]").disabled,revisit);
    check(recognized===1,"reopening performed OCR without consent");
    revisit.querySelector("[data-action=ocr]").click();
    await wait(()=>revisit.querySelector("[aria-pressed=true]"),revisit);
    scanCtx.abort();
    const raw=document.createElement("input"), editor=document.createElement("div");
    const binding=new AbortController();
    let pinned;
    window.OmicFlowPdf.viewer(editor,{signal:binding.signal,tr:zh=>zh},null,{raw,apply:x=>{pinned=x;}});
    load(editor,sample());
    await wait(()=>editor.querySelector("canvas"),editor);
    const target=[...editor.querySelectorAll(".pdf-results button")].find(b=>b.line.kind==="row");
    target.click();
    await wait(()=>target.getAttribute("aria-pressed")==="true",editor);
    const setRaw=value=>{raw.value=value;raw.dispatchEvent(new Event("input"));};
    const pin=editor.querySelector(".pdf-grid .lab-stack > button");
    check(pin.disabled,"empty raw value enabled a pin");
    setRaw("12");
    check(!pin.disabled,"typing after picking the row did not refresh the button");
    setRaw("2");
    check(pin.disabled,"a partial value was pinnable");
    setRaw("12");
    raw.value="2";
    pin.click();
    check(pin.disabled&&!pinned,"click did not recheck the current raw value");
    setRaw("12");pin.click();
    check(pinned?.page===1&&pinned.text==="A 12"&&pinned.sha256===sha256,"wrong source pinned");
    editor.querySelector(".lab-row button").click();
    setRaw("12");
    check(pin.disabled&&!editor.querySelector("canvas"),"close retained an active line");
    const layout=window.OmicFlowPdfLayout;
    const originalLines=layout.lines;
    try {
      // Well below the fragment limit, but more arguments than push(...rows) accepts.
      layout.lines=(_,view,n)=>n===1?Array(150000).fill({page:1,kind:"text",columns:[{text:"Dense"}],text:"Dense"}):[];
      load(editor,sample());
      await wait(()=>editor.querySelector("canvas")||editor.querySelector(".lab-error"),editor);
      check(editor.querySelector("canvas")&&editor.textContent.includes("150000"),"dense pages overflowed the argument stack");
    } finally {
      layout.lines=originalLines;
      binding.abort();
    }
    if(native===true) return "ok";
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(e){
    if(native===true) throw e;
    await fetch("/report",{method:"POST",body:String(e.stack||e)});
  }
};
