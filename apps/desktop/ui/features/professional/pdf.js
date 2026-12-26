"use strict";

(() => {
  const el=(tag,text="",className="")=>Object.assign(document.createElement(tag),{textContent:text,className});
  function group(cls,...children) {
    const div=el("div","",cls);
    div.append(...children);
    return div;
  }
  function button(label,action) {
    const b=el("button",label);
    b.type="button";b.onclick=action;
    return b;
  }

  function viewer(root,{tr,signal},saved=null,pin=null) {
    const file=el("input"), search=el("input"), page=el("input");
    file.type="file"; file.accept=".pdf"; file.name="pdf";
    search.type="search"; search.placeholder=tr("查找原文或数值","Find text or values");
    page.type="number";page.min=1;page.value=1;page.setAttribute("aria-label",tr("页码","Page"));
    const status=el("p","","lab-muted"), details=el("p","","lab-muted"), result=el("div","","pdf-results");
    const sheet=el("div"), count=el("span"), selected=el("p");
    status.role="status";
    const layout=window.OmicFlowPdfLayout;
    let job,doc,serial=0,rendering,draw=0,sha256,lines,tables,selection;
    function stop() {
      serial++;draw++;
      rendering?.cancel();
      job?.destroy().catch(()=>{});
      job=doc=rendering=selection=null;
      attach.disabled=true;
    }
    signal.addEventListener("abort",stop,{once:true});
    function fail(e) {status.className="lab-error";status.textContent=String(e.message||e);}
    async function show(n,line) {
      if(!doc||!Number.isInteger(n)||n<1||n>doc.numPages) return;
      const id=++draw;
      rendering?.cancel();
      sheet.replaceChildren();
      page.value=n;
      selection=null;attach.disabled=true;selected.textContent="";
      try {
        const p=await doc.getPage(n);
        if(draw!==id) return;
        const small=p.getViewport({scale:1});
        const view=p.getViewport({scale:Math.min(2,1800/Math.max(small.width,small.height))});
        const canvas=el("canvas");
        canvas.width=Math.ceil(view.width);canvas.height=Math.ceil(view.height);
        const ctx=canvas.getContext("2d");
        rendering=p.render({canvasContext:ctx,viewport:view});
        await rendering.promise;
        if(draw!==id) return;
        rendering=null;
        if(line) {
          const [x,y,r,b]=line.bounds.map((v,i)=>v*(i%2?view.height:view.width)/1e6);
          ctx.fillStyle="rgba(255,198,25,.26)";ctx.strokeStyle="#a75500";ctx.lineWidth=2;
          ctx.fillRect(x,y,r-x,b-y);ctx.strokeRect(x,y,r-x,b-y);
          selected.textContent="p. "+n+" · "+line.text;
          selection={sha256,page:n,bounds:line.bounds,text:line.text};
          syncPin();
        }
        sheet.append(canvas);
        for(const item of result.children) item.setAttribute("aria-pressed",String(item.line===line));
      } catch(e) { if(draw===id) fail(e); }
    }
    function syncPin() {
      attach.disabled=!pin||!selection||!layout.supports(selection.text,pin.raw.value);
    }
    const attach=button(tr("标记包含原值的行","Pin row containing raw value"),()=>{
      syncPin();
      if(!attach.disabled) pin.apply(selection);
    });
    pin?.raw.addEventListener("input",syncPin,{signal});
    attach.hidden=!pin;attach.disabled=true;
    const download=button(tr("导出内容块与表格 JSON","Save blocks and tables as JSON"),()=>{
      const data={format:"omicflow-pdf-v1",sha256,pages:doc.numPages,coordinates:"top-left xyxy ppm",lines,tables};
      const a=el("a");
      a.href=URL.createObjectURL(new Blob([JSON.stringify(data)],{type:"application/json"}));
      a.download="evidence-"+sha256.slice(0,12)+".json";a.click();
      setTimeout(()=>URL.revokeObjectURL(a.href),30000);
    });
    const only=el("input");only.type="checkbox";
    const tableLabel=el("label",tr("仅表格候选","Table candidates"));tableLabel.prepend(only);
    const side=group("lab-stack",group("lab-row",page,count,tableLabel),search,result,selected,attach);
    const grid=group("pdf-grid",sheet,side);
    function list() {
      const q=search.value.trim().toLowerCase();
      const matches=lines.filter(l=>(!only.checked||l.kind!=="text")&&
        (q?l.text.toLowerCase().includes(q):l.page===page.valueAsNumber));
      result.replaceChildren();
      let index=0;
      const more=button(tr("更多","More"),append);
      function append() {
        more.remove();
        for(const line of matches.slice(index,index+60)) {
          const b=button("p. "+line.page+" · "+line.columns.map(c=>c.text).join("  │  "),()=>show(line.page,line));
          b.line=line;b.dataset.kind=line.kind;
          result.append(b); index++;
        }
        if(index<matches.length) result.append(more);
      }
      append();
      if(!matches.length) result.append(el("p",tr("未找到可提取的文字。扫描页需另行 OCR。","No matching text. Scans require OCR.")));
    }
    page.onchange=()=>{
      const n=Math.max(1,Math.min(doc.numPages,Math.floor(page.valueAsNumber||1)));
      show(n);list();
    };
    search.oninput=only.onchange=list;
    grid.hidden=download.hidden=true;
    const clear=button(tr("关闭文件","Close file"),()=>{
      stop();file.value="";status.textContent=details.textContent=selected.textContent="";
      lines=tables=[];result.replaceChildren();sheet.replaceChildren();
      grid.hidden=download.hidden=true;
    });
    file.onchange=async()=>{
      const f=file.files[0];
      if(!f) return;
      stop();
      const id=serial;
      status.className="lab-muted";status.textContent=tr("正在本地解析…","Reading locally…");
      grid.hidden=download.hidden=true; details.textContent="";search.value="";only.checked=false;
      sheet.replaceChildren();result.replaceChildren();
      try {
        if(f.size>64*1024*1024) throw Error(tr("文件超过 64 MiB。","File exceeds 64 MiB."));
        const data=new Uint8Array(await f.arrayBuffer());
        const digest=Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256",data)),n=>n.toString(16).padStart(2,"0")).join("");
        if(id!==serial) return;
        sha256=digest;
        details.textContent="SHA-256 "+sha256;
        if(saved&&saved.sha256!==sha256) throw Error(tr("文件指纹已改变，请重新核对。移除旧定位后可另选来源。","File changed. Recheck the source and remove the old locator before replacing it."));
        const pdf=await import("../../vendor/pdfjs/pdf.min.js");
        if(id!==serial) return;
        pdf.GlobalWorkerOptions.workerSrc=new URL("vendor/pdfjs/pdf.worker.min.js",document.baseURI).href;
        job=pdf.getDocument({data,isEvalSupported:false,useSystemFonts:true,useWasm:false,maxImageSize:16000000});
        const current=await job.promise;
        if(id!==serial) return;
        if(current.numPages>500) throw Error(tr("超过 500 页，请拆分后查看。","Split documents over 500 pages."));
        const blocks=[];
        let size=0, fragments=0;
        for(let n=1;n<=current.numPages;n++) {
          if(id!==serial) return;
          status.textContent=tr("正在解析 ","Reading ")+n+" / "+current.numPages;
          const p=await current.getPage(n);
          const {items}=await p.getTextContent();
          if(id!==serial) return;
          for(const item of items) size+=item.str?.length||0;
          fragments+=items.length;
          if(size>3000000||fragments>250000) throw Error(tr("文本过多，请拆分文件。","Too much text. Split the PDF."));
          for(const line of layout.lines(items,p.getViewport({scale:1}),n,pdf.Util.transform))blocks.push(line);
          p.cleanup();
        }
        doc=current; lines=blocks;tables=layout.tables(lines);
        page.max=doc.numPages;count.textContent="/ "+doc.numPages;
        const found=saved&&lines.find(l=>l.page===saved.page&&l.text===saved.text&&l.bounds.join()===saved.bounds.join());
        if(saved&&!found) throw Error(tr("原定位无法复现，请重新核对。","The saved region could not be reproduced. Recheck it."));
        status.textContent=tr("可提取行数 ","Lines ")+lines.length+tr(" · 表格候选 "," · Table candidates ")+tables.length;
        grid.hidden=download.hidden=false;
        show(found?.page||1,found);list();
      } catch(e) { if(id===serial) { stop(); fail(e); } }
    };
    root.append(el("p",tr("本地读取文字层，限 64 MiB、500 页。表格按列位置推断，请对照页面核实。","Local text layer only, up to 64 MiB and 500 pages. Verify inferred columns against the page."),"lab-muted"),
      group("lab-row",file,clear,download),status,details,grid);
    return stop;
  }
  window.OmicFlowPdf={viewer};
  window.OmicFlowLab.register({id:"pdf",title:["PDF 精读","PDF evidence"],mount(root,ctx){
    root.classList.add("lab-stack");
    viewer(root,ctx);
  }});
})();
