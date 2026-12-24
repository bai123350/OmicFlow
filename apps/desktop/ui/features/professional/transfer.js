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
    files.accept=".txt,.md,.csv,.tsv,.json,.bib";
    const extra=stack(note(tr("包含本项目日志、档案摘要、登记方案和已导入资料。不会复制账号、运行任务或整个目录。","Includes journal entries, archive summaries, protocols and imported records. Accounts, running jobs and project folders stay on this device.")),
      optIn,labeled(tr("可选 UTF-8 文本附件，每份 ≤ 1 MiB","Optional UTF-8 files, each ≤ 1 MiB"),files));
    mode.onchange=()=>{extra.hidden=mode.value!=="project";};
    const send=button("export",tr("导出到 reports","Export to reports"),async()=>{
      const attachments=[];
      if(mode.value==="project"){
        const selected=Array.from(files.files);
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
    const receive=button("import",tr("确认导入当前项目","Import into this project"),async()=>{
      if(!preview) return;
      const next=await call({action:"import",...preview});
      if(!active()) return;
      data=next;
      file.value="";
      preview=null; summary.textContent=""; receive.disabled=true;
      draw();
      report(tr("已导入。可在论文写作中查阅稿件，移交资料仅供复核。","Imported. Open Manuscript for drafts. Imported records are read-only."));
    });
    receive.disabled=true;
    file.onchange=()=>run(async()=>{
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
      receive.disabled=false;
    });
    const incoming=panel(tr("恢复或接收意见","Restore or receive feedback"),
      note(tr("摘要只检查完整性，无法证明来源或复核人身份。请核实发送人。已有稿件不会被覆盖，导入不会执行代码。",
        "Checksums do not authenticate senders. Verify authors independently. Imports never overwrite drafts or execute code.")),
      labeled(tr("选择项目包并预览","Choose and preview a package"),file),summary,receive);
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
      records.replaceChildren(...data.records.map(r=>{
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
    root.replaceChildren(message,grid,peer,material);
    draw();
  },
});
