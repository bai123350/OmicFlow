"use strict";

window.OmicFlowLab.register({
  id:"transfer",title:["项目移交","Handoff"],
  async mount(root,{invoke,projectPath,sessionId,tr,active,beforeLeave}) {
    const call=request=>invoke("project_transfer",{projectPath,sessionId,request});
    const el=(tag,text,id)=>{
      const n=document.createElement(tag);
      if (id) n.id="transfer-"+id;
      if (text!=null) n.textContent=text;
      return n;
    };
    const stack=(...children)=>{
      const div=el("div");
      div.className="lab-stack";
      div.append(...children);
      return div;
    };
    const panel=(title,...items)=>{
      const box=stack(el("h3",title),...items);
      box.classList.add("lab-panel");
      return box;
    };
    const labeled=(title,input)=>{
      const label=el("label",title);
      label.append(input);
      return label;
    };
    const pick=(id,choices)=>{
      const input=el("select",null,id);
      for(const [key,name] of choices) input.add(new Option(name,key));
      return input;
    };
    const note=text=>{
      const n=el("p",text);
      n.className="lab-muted";
      return n;
    };
    let data=await call({action:"read"});
    if(!active()) return;
    let busy=false,preview;
    const message=el("p");
    message.setAttribute("role","status");
    const report=(text,error=false)=>{
      message.className=error?"lab-error":"lab-muted";
      message.textContent=text;
      message.scrollIntoView({block:"nearest"});
    };
    async function run(work) {
      if(busy||!active()) return;
      root.inert=busy=true;
      message.textContent="";
      try { await work(); }
      catch(error) {if(active()) report(String(error),true);}
      finally {root.inert=busy=false;}
    }
    const button=(id,label,fn)=>{
      const b=el("button",label,id);
      b.type="button";
      b.onclick=()=>run(fn);
      return b;
    };
    const mode=pick("mode",[
      ["project",tr("项目资料与稿件","Project records and manuscript")],
      ["manuscript",tr("仅稿件历史及意见","Manuscript and reviews")],
      ["reviews",tr("仅返回复核意见","Reviews only")],
    ]);
    const notebooks=el("input",null,"notebooks");
    notebooks.type="checkbox";
    const optIn=el("div",tr("包含当前会话笔记代码、文本输出及已导入的笔记","Include this session's notebook code and text output, and imported notebooks"));
    optIn.className="lab-row";
    notebooks.setAttribute("aria-label",optIn.textContent);
    optIn.prepend(notebooks);
    const files=el("input",null,"attachments");
    files.type="file";
    files.multiple=true;
    const binaries=el("input",null,"binaries");
    binaries.type="file";binaries.multiple=true;
    const inventory=stack();
    async function digestOf(bytes) {
      const hash=await crypto.subtle.digest("SHA-256",bytes);
      return Array.from(new Uint8Array(hash),n=>n.toString(16).padStart(2,"0")).join("");
    }
    function showArtifacts(box,items=[]) {
      box.replaceChildren();
      if(!items.length) return;
      const verified=items.filter(a=>a.bytes!=null).length;
      box.append(el("strong",tr("随包产物已核对 ","Bundled files checked ")+verified+" / "+items.length));
      for(const a of items) {
        const summary=el("summary",a.name+" · v"+a.version+" · "+(a.bytes==null?
          tr("未附原件，无法复核","Original unavailable"):tr("摘要相符","Digest matched")+" · "+a.bytes+" B"));
        const row=el("details");
        row.append(summary,note(tr("涉及章节 ","Sections ")+((a.sections||[]).join(" / ")||"—")),
          note("SHA-256 "+(a.sha256||"—")),note(tr("档案摘要 ","Archive digest ")+a.source_digest));
        if(a.sha256) {
          const check=el("input");check.type="file";
          const status=el("p");
          check.onchange=()=>{
            status.textContent="";
            const f=check.files[0];
            if(!f) return;
            run(async()=>{
              if(f.size>64*1024*1024) throw Error(tr("单独复核限 64 MiB。","Recheck files up to 64 MiB."));
              const match=await digestOf(await f.arrayBuffer())===a.sha256;
              status.className=match?"lab-muted":"lab-error";
              status.textContent=f.name+" · "+(match?tr("摘要相符","Digest matched"):tr("摘要不符，请复核上述章节","Digest mismatch. Recheck the sections above."));
            });
          };
          row.append(labeled(tr("仅在本机复核原件","Recheck a local copy"),check),status);
        }
        box.append(row);
      }
    }
    files.accept=".txt,.md,.csv,.tsv,.json,.bib";
    const extra=stack(note(tr("包含本项目日志、档案摘要、登记方案和已导入资料。不会复制账号、运行任务或整个目录。","Includes journal entries, archive summaries, protocols and imported records. Accounts, running jobs and project folders stay on this device.")),
      optIn,labeled(tr("可选 UTF-8 文本附件，每份 ≤ 1 MiB","Optional UTF-8 files, each ≤ 1 MiB"),files),
      button("inventory",tr("检查分析产物清单","Inspect analysis inventory"),async()=>{
        const items=await call({action:"inventory"});
        showArtifacts(inventory,items);
        if(!items.length) inventory.append(note(tr("无分析产物。","No analysis artifacts.")));
      }),inventory,
      labeled(tr("附带与清单指纹相符的原件，每份 ≤ 8 MiB","Include originals matching the inventory, up to 8 MiB each"),binaries),
      note(tr("原件按字节完整分享，含文件内元数据。请先排查敏感信息。","Files include embedded metadata. Check for private information first.")));
    mode.onchange=()=>{extra.hidden=mode.value!=="project";};
    const send=button("export",tr("导出到 reports","Export to reports"),async()=>{
      const attachments=[];
      if(mode.value==="project"){
        const selected=Array.from(files.files);
        const originals=Array.from(binaries.files);
        if(originals.length+selected.length>32||originals.reduce((n,f)=>n+f.size,0)>9*1024*1024)
          throw Error(tr("附件数量或总大小超限。","Attachment selection is too large."));
        for(const f of originals) {
          if(f.size>8*1024*1024) throw Error(f.name+" > 8 MiB");
          const bytes=new Uint8Array(await f.arrayBuffer());
          let raw="";
          for(let i=0;i<bytes.length;i+=16384) raw+=String.fromCharCode(...bytes.subarray(i,i+16384));
          attachments.push({kind:"artifact",title:await digestOf(bytes),content:btoa(raw)});
        }
        if(selected.length>32 || selected.reduce((n,f)=>n+f.size,0)>12*1024*1024) throw Error(tr("附件数量或总大小超限。","Attachment selection is too large."));
        for(const f of selected) {
          if(f.size>1024*1024) throw Error(f.name+" > 1 MiB");
          attachments.push({kind:"attachment",title:f.name,content:new TextDecoder("utf-8",{fatal:true}).decode(await f.arrayBuffer())});
        }
      }
      const result=await call({action:"export",mode:mode.value,notebooks:mode.value==="project"&&notebooks.checked,attachments});
      if(active()) report(result.path);
    });
    send.className="lab-primary";
    const out=panel(tr("打包项目","Export a project"),labeled(tr("移交范围","Contents"),mode),extra,
      note(tr("项目包是明文 JSON，限 12 MiB。分享前请检查附件、代码和研究资料是否可公开。","Plain JSON, 12 MiB maximum. Check attachments, code and research content before sharing.")),send);

    const file=el("input",null,"file");
    file.type="file";
    file.accept=".json";
    const summary=el("p");
    const incomingFiles=stack(),storedFiles=stack();
    const receive=button("import",tr("确认导入当前项目","Import into this project"),async()=>{
      if(!preview) return;
      const next=await call({action:"import",...preview});
      if(!active()) return;
      data=next;
      file.value="";
      incomingFiles.replaceChildren();
      preview=null; summary.textContent=""; receive.disabled=true;
      draw();
      report(tr("已导入。可在论文写作中查阅稿件，移交资料仅供复核。","Imported. Open Manuscript for drafts. Imported records are read-only."));
    });
    receive.disabled=true;
    file.onchange=()=>run(async()=>{
      incomingFiles.replaceChildren();
      preview=null; summary.textContent=""; receive.disabled=true;
      const f=file.files[0];
      if(!f) return;
      if(f.size>12*1024*1024) throw Error(tr("超过 12 MiB。","File exceeds 12 MiB."));
      const text=await f.text();
      const info=await call({action:"inspect",file:text});
      if(!active()) return;
      summary.textContent=[info.title,tr("稿件版本 ","Revisions ")+info.papers,tr("只读资料 ","Records ")+info.records,
        tr("复核意见 ","Reviews ")+info.reviews,...(info.names||[]),"SHA-256 "+info.digest].filter(Boolean).join(" · ");
      preview={file:text,digest:info.digest};
      showArtifacts(incomingFiles,info.artifacts);
      receive.disabled=false;
    });
    const incoming=panel(tr("恢复或接收意见","Restore or receive feedback"),
      note(tr("摘要只检查完整性，无法证明来源或复核人身份。请核实发送人。已有稿件不会被覆盖，导入不会执行代码。",
        "Checksums do not authenticate senders. Verify authors independently. Imports never overwrite drafts or execute code.")),
      labeled(tr("选择项目包并预览","Choose and preview a package"),file),summary,incomingFiles,receive);
    const papers=el("select",null,"paper");
    const reviewer=el("input",null,"reviewer");
    const decision=pick("decision",[["revise",tr("需修改","Revise")],["accept",tr("通过","Accept")],["reject",tr("不通过","Reject")]]);
    const reason=el("textarea",null,"reason");
    reason.rows=3;
    const reviews=stack(), records=stack();
    reviews.id="transfer-reviews";records.id="transfer-records";
    const add=button("review",tr("记录复核意见","Save feedback"),async()=>{
      const target=data.papers.find(p=>identity(p)===papers.value);
      if(!target) throw Error(tr("请重新选择稿件。","Select a revision."));
      const review={revision:target.revision,digest:target.digest,reviewer:reviewer.value.trim(),
        decision:decision.value,reason:reason.value.trim()};
      const next=await call({action:"review",review});
      if(!active()) return;
      data=next;reason.value="";draw();
      report(tr("意见已保存。选择“仅返回复核意见”即可生成回传包。","Saved. Export Reviews only to return feedback."));
    });
    const peer=panel(tr("同行复核","Peer review"),labeled(tr("核对稿件及摘要","Review target and digest"),papers),
      labeled(tr("复核人（自述）","Reviewer (self-reported)"),reviewer),
      labeled(tr("判断","Decision"),decision),labeled(tr("理由","Reason"),reason),add,reviews);
    beforeLeave(()=>!busy && (!reason.value.trim() || window.confirm(tr("放弃未保存的复核意见？","Discard unsaved feedback?"))));
    const material=panel(tr("已导入的只读资料","Imported records"),records);
    const identity=p=>p.revision+"-"+p.digest;
    function draw(){
      const previous=papers.value;
      papers.replaceChildren();
      data.papers.forEach(p=>papers.add(new Option("v"+p.revision+" · "+p.title+" · "+p.digest,identity(p))));
      if(previous) papers.value=previous;
      add.disabled=!data.papers.length;
      reviews.replaceChildren(...data.reviews.map(r=>el("p","v"+r.revision+" · "+r.reviewer+" · "+r.decision+" · "+r.reason)));
      if(add.disabled) reviews.append(note(tr("请先保存或导入稿件。","Save or import a manuscript first.")));
      material.hidden=!data.records.length;
      showArtifacts(storedFiles,data.artifacts);
      records.replaceChildren(...data.records.map(r=>{
        if(r.kind==="artifact") return button(null,tr("另存二进制原件 ","Save binary copy ")+r.title.slice(0,12),async()=>{
          const bytes=Uint8Array.from(atob(r.content),c=>c.charCodeAt(0));
          if(await digestOf(bytes)!==r.title) throw Error(tr("原件摘要不符。","File digest mismatch."));
          const a=el("a");
          a.href=URL.createObjectURL(new Blob([bytes],{type:"application/octet-stream"}));
          a.download=r.title+".bin";a.click();
          setTimeout(()=>URL.revokeObjectURL(a.href),30000);
        });
        const row=el("details");
        const text=el("pre");
        row.ontoggle=()=>{text.textContent=row.open?r.content:"";};
        row.append(el("summary",r.kind+" · "+r.title),text,button(null,tr("另存文本","Save text copy"),async()=>{
          const item=await call({action:"extract",digest:r.digest});
          if(active()) report(item.path);
        }));
        return row;
      }));
    }
    const grid=stack(out,incoming);
    grid.classList.add("transfer-grid");
    root.className="lab-page lab-stack";
    root.replaceChildren(message,grid,storedFiles,peer,material);
    draw();
  },
});
