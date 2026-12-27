"use strict";
window.OmicFlowLab.register({
  id:"session-fork",title:["另开探索","Fork session"],
  mount(root,{projectPath,sessionId,tr,active,invoke}){
    const make=(tag,text)=>{
      const node=document.createElement(tag);
      if(text!=null)node.textContent=text;
      return node;
    };
    const status=make("p"),heading=make("h3",tr("从这一轮另开探索","Start a branch at this turn"));
    status.setAttribute("role","status");
    root.append(heading,make("p",tr("仅创建本地来源摘要。不会复制原始提问、临时授权、审批状态、后台任务或外发材料，也不会调用模型。","Create a local provenance summary. Original prompts, temporary grants, approvals, background tasks and sent material stay behind. No model call.")),status);
    const api=request=>invoke("fork_session",{projectPath,sessionId,request});
    const option=text=>{
      const label=make("label"),el=make("input");
      el.type="checkbox";label.append(el,text);root.append(label);return el;
    };
    let version=0,busy=false;
    async function load(){
      const {points,effects}=await api({action:"list"});
      if(!active())return;
      root.append(make("p",effects));
      if(!points.length){root.append(make("p",tr("当前会话暂无可分叉的轮次。","This session has no turns yet.")));return;}
      const choice=make("select");
      choice.setAttribute("aria-label",tr("保留至第几轮","Last turn to include"));
      for(const point of points){
        choice.add(new Option("#"+point.ordinal+" · "+(point.description||tr("无可核实项目资料，仅保留来源","No verified project data, provenance only")),String(point.ordinal)));
      }
      root.append(choice);
      const reference=option(tr(" 注明原课题与版本号，仅作引用"," Include study and version numbers as references only"));
      const findings=option(tr(" 附带可核实的候选假设摘录"," Include verified excerpts of proposed hypotheses"));
      const output=make("pre"),create=make("button",tr("按预览另开探索","Create branch as previewed"));
      create.type="button";create.dataset.action="create";create.disabled=true;
      root.append(output,create);
      let draft;
      async function preview(){
        const ticket=++version;
        draft=null;create.disabled=true;output.textContent="";
        const point={ordinal:Number(choice.value),reference:reference.checked,findings:findings.checked};
        try{
          const result=await api({action:"preview",...point});
          if(!active()||ticket!==version)return;
          output.textContent=result.summary;
          draft={...point,digest:result.digest,creation:crypto.randomUUID()};
          status.textContent="";create.disabled=false;
        }catch(e){if(active()&&ticket===version)status.textContent=String(e);}
      }
      choice.onchange=reference.onchange=findings.onchange=preview;
      create.onclick=async()=>{
        if(!draft||busy||!active())return;
        busy=true;choice.disabled=reference.disabled=findings.disabled=create.disabled=true;
        try{
          const {id}=await api({action:"create",...draft});
          if(!active())return;
          await window.KagentChat.selectSession(id,sessionId);
          if(active())document.getElementById("lab-close").click();
        }catch(e){
          if(!active())return;
          status.textContent=String(e);
          busy=false;choice.disabled=reference.disabled=findings.disabled=create.disabled=false;
        }
      };
      await preview();
    }
    return load();
  },
});
