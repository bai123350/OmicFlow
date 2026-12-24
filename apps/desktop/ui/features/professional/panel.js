"use strict";

window.OmicFlowLab.register({
  id:"panel",title:["交叉审查","Cross-review"],
  mount(root,{tr,active,invoke,beforeLeave,projectPath,sessionId}) {
    const el=(tag,text="",cls="")=>{
      const e=document.createElement(tag);
      e.className=cls;
      e.textContent=text;
      return e;
    };
    const group=(cls,...children)=>{
      const e=el("div","",cls);
      e.append(...children);
      return e;
    };
    const row=(...children)=>group("lab-row",...children);
    const stack=(...children)=>group("lab-stack",...children);
    const note=text=>el("p",text,"lab-muted");
    const btn=(name,text,fn)=>{
      const b=el("button",text);
      b.type="button";
      b.dataset.action=name;
      b.onclick=fn;
      return b;
    };
    const field=(title,input)=>{
      const e=el("label",title);
      e.append(input);
      return e;
    };
    const menu=(name,choices)=>{
      const s=el("select");
      s.name=name;
      for(const [key,value] of choices) s.add(new Option(value,key));
      return s;
    };
    const area=(name,max,rows)=>{
      const e=el("textarea");
      e.name=name;
      e.maxLength=max;
      e.rows=rows;
      return e;
    };
    const roles=[tr("研究者","Researcher"),tr("统计审查者","Statistical reviewer"),
      tr("反方审稿人","Adversarial reviewer"),tr("交叉复核","Cross-check")];
    const stances={retain:tr("建议保留","Retain"),revise:tr("建议修改","Revise"),uncertain:tr("依据不足","Uncertain")};
    const outcomes={defer:tr("待核","Defer"),accept:tr("采纳","Accept"),decline:tr("不采纳","Decline")};
    const kinds={metric:tr("指标","Metric"),abstract:tr("摘要","Abstract"),fulltext_excerpt:tr("原文摘录","Excerpt"),chapter:tr("章节","Chapter")};
    const status=el("p","","lab-muted");
    status.setAttribute("role","status");
    const body=el("fieldset","","lab-stack");
    root.classList.add("lab-stack");
    root.append(status,body);
    let data,busy=false;
    const drafts=new Set();
    const discard=()=>!drafts.size||window.confirm(tr("放弃未提交的内容？","Discard unsaved changes?"));
    beforeLeave(()=>!busy&&discard());
    const report=(msg,error=false)=>{
      status.className=error?"lab-error":"lab-muted";
      status.textContent=msg;
      if(error) status.scrollIntoView({block:"nearest"});
    };
    async function send(request){
      if(!active()||busy) return;
      if(request.action!=="read"){
        const saving=request.action==="run"?"claim":request.report;
        if([...drafts].some(id=>id!==saving)&&!discard())return;
      }
      busy=true;
      body.disabled=true;
      report(request.action==="run"?tr("正在审查，请等待本轮完成…","Review in progress…"):tr("正在读取…","Loading…"));
      try{
        const result=await invoke("review_panel",{projectPath,sessionId,request});
        if(!active())return;
        data=result;
        drafts.clear();
        render(request.action==="read"?null:result.history[0]?.id);
        report(request.action==="read"?"":tr("已保存到当前课题。","Saved to this study."));
        status.scrollIntoView({block:"nearest"});
      }catch(e){
        if(!active())return;
        if(!data)body.replaceChildren(btn("reload",tr("重试","Retry"),()=>read()));
        report(String(e),true);
      }finally{
        busy=false;
        body.disabled=false;
      }
    }
    const read=before=>{
      if(discard())return send(before?{action:"read",study:data.study,before}:{action:"read"});
    };
    const caption=item=>[item.key,kinds[item.kind]||item.kind,item.title,
      item.clipped?tr("节选","Truncated"):""].filter(Boolean).join(" · ");
    function quote(text,mark){
      const passage=el("p","","panel-text");
      const pos=mark?text.indexOf(mark):-1;
      if(pos<0)passage.textContent=text;
      else passage.append(text.slice(0,pos),el("mark",mark),text.slice(pos+mark.length));
      return passage;
    }
    function compose(){
      const {chapters,sources}=data.library;
      const source=menu("chapter",[["",tr("输入研究主张","Enter a claim")],...chapters.map(c=>[c.key,caption(c)])]);
      const claim=area("claim",1600,4);
      const choice=group("panel-choices");
      const selected=new Map();
      const checkboxes=[];
      const rules=btn("rules",tr("离线规则检查","Run offline checks"),()=>run(false));
      const runModel=btn("model",tr("发给模型审查","Send to model"),()=>run(true));
      runModel.className="lab-primary";
      const info=note("");
      const filter=el("input");
      filter.type="search";
      filter.placeholder=tr("搜索标题、摘录或编号","Search titles, excerpts or IDs");
      filter.setAttribute("aria-label",filter.placeholder);
      const current=note("");
      function sync(){
        const allowed=!!claim.value.trim() && (source.value||selected.size);
        rules.disabled=!allowed;
        runModel.disabled=!allowed||!data.model;
        info.textContent=tr("已选依据 ","Selected ")+selected.size+" / 4";
        let shown=0;
        for(const [check,label] of checkboxes){
          check.disabled=!check.checked && selected.size>=4;
          label.hidden=!check.checked && !label.textContent.toLowerCase().includes(filter.value.trim().toLowerCase());
          if(!label.hidden)shown++;
        }
        current.textContent=shown?"":tr("未找到可用材料。先在课题中保存摘要、原文摘录或成功实验的指标。","No matches. Save a reading or successful experiment in this study.");
      }
      const change=()=>{drafts.add("claim");sync();};
      let chapterKey="";
      source.onchange=()=>{
        const original=chapters.find(c=>c.key===chapterKey)?.text||"";
        if(claim.value.trim()&&claim.value!==original&&
           !window.confirm(tr("更换章节会覆盖编辑中的主张，继续吗？","Replace the edited claim with the selected chapter?"))){
          source.value=chapterKey;
          return;
        }
        chapterKey=source.value;
        claim.value=chapters.find(c=>c.key===source.value)?.text||"";
        change();
      };
      claim.oninput=change;
      filter.oninput=sync;
      for(const item of sources){
        const check=el("input");
        check.type="checkbox";
        check.value=item.key;
        check.name="evidence";
        const label=el("label","","panel-option");
        const detail=stack(el("strong",caption(item)),quote(item.text));
        label.append(check,detail);
        check.onchange=()=>{
          if(check.checked)selected.set(item.key,item);else selected.delete(item.key);
          change();
        };
        choice.append(label);
        checkboxes.push([check,label]);
      }
      const receiver=data.model?[data.model.provider,data.model.model,data.model.base_url].filter(Boolean).join(" · "):"";
      function run(online){
        const target={claim:claim.value.trim(),chapter:source.value||null,evidence:[...selected.keys()]};
        if(online){
          const text=tr("将待审文字和选定摘录发给 ","Send the claim and selected text to ")+receiver+"\n"+
            tr("共 4 次请求，前三次独立审查，第四次还会发送三方意见。请确认分享权限。","Four calls. The last call also includes all three reviews. Confirm permission to share.")+
            "\n\n[0] "+target.claim+[...selected.values()].map((s,i)=>"\n\n["+(i+1)+"] "+s.text).join("");
          if(!window.confirm(text))return;
        }
        return send({action:"run",study:data.study,revision:data.revision,target,mode:online?"model":"rules",confirmed:online});
      }
      sync();
      return group("lab-stack lab-panel",
        el("h4",tr("选择主张和依据","Claim and evidence")),
        field(tr("本项目最新稿件或自拟主张","Latest project manuscript or custom claim"),source),
        field(tr("待审文字 · 选章节后可截取连续原文，最多 1,600 字","Claim · use a continuous chapter excerpt, up to 1,600 characters"),claim),
        note(tr("自拟主张须选择至少一份依据。依据最多展示前 600 字，题录不参与审查。",
          "A custom claim needs evidence. Each passage shows up to 600 characters. Metadata-only records are excluded.")),
        row(filter,info),choice,current,
        note(tr("离线检查仅匹配原句、统计关键词和强断言词。模型审查由同一模型分别承担三种角色，再交叉复核。意见均需人工核对。",
          "Offline checks match quotations, statistical keywords and strong claims. Model review uses three independent roles and a fourth cross-check on the same model. Verify all advice.")),
        note(receiver||tr("当前没有可用的对话模型。","No chat model selected.")),row(rules,runModel));
    }
    function history(item,open){
      const {packet,model,review}=item.data;
      const box=el("details","","lab-panel");
      const summary=el("summary","#"+item.id+" · "+item.created.slice(0,19)+" · "+
        (model||tr("离线规则","Offline checks"))+" · "+packet.claim.slice(0,65));
      box.open=open;
      box.append(summary);
      const snippets=[packet.claim,...packet.evidence.map(s=>s.text)];
      const labels=[packet.chapter?caption(packet.chapter):tr("自拟主张","Claim"),...packet.evidence.map(caption)];
      const list=stack(quote(packet.claim),note(review.divided?tr("三方处理建议有分歧","Recommendations differ"):tr("三方处理建议一致","Recommendations agree")));
      if(item.stale)list.prepend(el("p",tr("稿件或依据已变更或不在当前材料中，仅供历史回查。","Material changed or unavailable. Read-only history."),"lab-error"));
      const refs=el("details");
      refs.append(el("summary",tr("当时的依据与版本","Snapshot and versions")));
      for(const ref of [packet.chapter,...packet.evidence].filter(Boolean)){
        refs.append(el("strong",caption(ref)),note("SHA-256 "+ref.digest),quote(ref.text));
      }
      list.append(refs);
      for(const [i,finding] of review.findings.entries()){
        const detail=el("details");
        detail.append(el("summary","["+finding.source+"] "+labels[finding.source]),
          quote(snippets[finding.source],finding.quote));
        const card=group("lab-stack panel-finding",el("strong",roles[i]+" · "+stances[finding.stance]),
          el("p",finding.comment),detail);
        for(const [,date,d] of item.decisions)if(d.role===i){
          card.append(note(date.slice(0,19)+" · "+outcomes[d.outcome]+" · "+d.note));
        }
        list.append(card);
      }
      if(!item.stale){
        const role=menu("role",roles.map((v,i)=>[i,v]));
        const outcome=menu("outcome",Object.entries(outcomes));
        const reason=area("note",800,2);
        const resolve=btn("resolve",tr("保存处理意见","Record decision"),()=>{
          if(!reason.value.trim())return;
          send({action:"resolve",study:data.study,revision:data.revision,report:item.id,
            decision:{role:Number(role.value),outcome:outcome.value,note:reason.value.trim()}});
        });
        resolve.disabled=true;
        role.setAttribute("aria-label",tr("审查角色","Reviewer"));
        outcome.setAttribute("aria-label",tr("处理结果","Decision"));
        reason.oninput=()=>{
          resolve.disabled=!reason.value.trim();
          if(resolve.disabled)drafts.delete(item.id);else drafts.add(item.id);
        };
        list.append(row(role,outcome),field(tr("人工处理理由","Decision rationale"),reason),resolve);
      }
      box.append(list);
      return box;
    }
    function render(open){
      const heading=el("h3",tr("交叉审查","Cross-review")+(data.study?" · #"+data.study:""));
      body.replaceChildren(row(heading,btn("reload",tr("刷新","Refresh"),()=>read())));
      if(!data.study){
        body.append(note(tr("请先在当前项目中选定课题。","Select a study in the project first.")));
        return;
      }
      const form=el("details");
      form.append(el("summary",tr("新建审查","New review")),compose());
      form.open=!open;
      body.append(form,el("h4",tr("课题审查历史","Study reviews")));
      if(!data.history.length)body.append(note(tr("暂无记录。","No reviews yet.")));
      for(const item of data.history)body.append(history(item,item.id===open));
      if(data.more)body.append(btn("older",tr("更早的记录","Older reviews"),()=>read(data.history.at(-1).id)));
    }
    return read();
  }
});
