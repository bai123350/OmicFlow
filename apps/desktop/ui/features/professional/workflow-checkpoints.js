"use strict";
window.OmicFlowLab.register({
  id:"workflow-checkpoints", title:["工作流恢复","Workflow recovery"],
  mount(root,{projectPath,sessionId,tr,active,invoke}){
    const make=(tag,text)=>{
      const node=document.createElement(tag);
      if(text!=null)node.textContent=text;
      return node;
    };
    const button=(action,label,click)=>{
      const b=make("button",label);
      b.type="button";b.dataset.action=action;b.onclick=click;
      return b;
    };
    const labels={
      unknown:tr("结果未确认","Unconfirmed"),
      failed:tr("明确失败","Failed"),
      done:tr("可复用","Reusable"),
      omitted:tr("未保存输出","Output unavailable"),
      waiting:tr("待审阅","Review required"),
      approved:tr("已批准","Approved"),
    };
    const controls=make("div"),items=make("div"),status=make("p");
    status.setAttribute("role","status");
    controls.className=items.className="lab-stack";
    root.append(make("h3",tr("恢复未完成的模板工作流","Resume unfinished templates")),
      make("p",tr("默认只记步骤状态和输入摘要。允许后，本项目当前会话的新工作流会在本机保留材料与步骤输出，完成后删除恢复副本。普通聊天回执单独保留。","By default only status and input fingerprints are kept. Opt in to store material and outputs locally for new runs here until completion. Chat receipts are separate.")),
      controls,status,items);
    let busy=false;
    async function update(request={action:"list"}){
      if(!active()||busy)return;
      busy=true;status.textContent=tr("正在核对…","Checking…");
      try{
        const state=await invoke("workflow_checkpoints",{projectPath,sessionId,request});
        if(!active())return;
        status.textContent="";
        controls.replaceChildren();items.replaceChildren();
        const label=make("label"),review=make("input");
        review.type="checkbox";review.checked=state.review===true;
        label.append(review,tr(" 终点汇总前审阅已有结果"," Review before final synthesis"));
        controls.append(label,button("allow",state.review==null?tr("允许保存并应用","Allow and apply"):tr("应用到新工作流","Apply to new runs"),
          ()=>update({action:"allow",review:review.checked})),button("refresh",tr("刷新","Refresh"),()=>update()));
        if(state.review!=null)controls.append(button("revoke",tr("撤回并清除恢复记录","Revoke and remove checkpoints"),()=>{
          if(confirm(tr("清除当前项目本会话的所有恢复记录？进行中的工作流也将无法续跑。","Remove all checkpoints for this project and session, including active runs?")))update({action:"revoke"});
        }));
        if(!state.items.length)items.append(make("p",tr("暂无待恢复工作流。","No unfinished runs.")));
        for(const item of state.items)render(item);
      }catch(e){if(active())status.textContent=String(e);}
      finally{busy=false;}
    }
    function render(item){
      const card=make("section");
      card.className="lab-stack";
      card.append(make("h4",item.template+" · "+item.model),make("small",item.id));
      if(item.material!=null)card.append(make("pre",item.material));
      const request=(action,step)=>update({action,id:item.id,digest:item.digest,step});
      const blocked=new Set();
      for(const [step,result] of Object.entries(item.steps)){
        card.append(make("strong",step+" · "+labels[result.status]));
        if(result.answer!=null)card.append(make("pre",result.answer));
        if(["omitted","unknown","waiting"].includes(result.status))blocked.add(result.status);
        if(item.active)continue;
        if(result.status==="unknown")card.append(button("confirm-failed",tr("已核实此步失败","Confirm failed step"),()=>{
          if(confirm(tr("只有确认服务未完成该请求，才可标记失败并允许重试。已核实吗？","Retry only after verifying the provider did not complete this request. Confirm failure?")))request("confirm_failed",step);
        }));
        if(result.status==="waiting")card.append(button("approve",tr("已审阅，批准此步","Approve reviewed step"),()=>request("approve",step)));
      }
      if(item.active)card.append(make("p",tr("执行中，稍后刷新。","Running. Refresh later.")));
      else{
        if(blocked.has("omitted"))card.append(make("p",tr("恢复所需输出未留存。请在新工作流重新提供完整原始材料。","Missing outputs. Start a new run with the original material.")));
        if(!blocked.size){
          card.append(make("p",tr("请核对原模型配置与材料。只填入对话草稿，由你发送。模板或专家改动会使相关步骤及后续结果失效。","Review the original model and material. You send the draft manually. Changed steps or experts invalidate descendants.")));
          card.append(button("restore",tr("准备恢复草稿","Prepare draft"),()=>{
            if(!active()||busy)return;
            const current=document.getElementById("chat-question").value.trim();
            if(item.material&&current&&current!==item.material.trim()){
              status.textContent=tr("请先处理对话框中已有草稿。","Resolve the existing draft first.");return;
            }
            try{
              window.KagentChat.attachAssistant({kind:"workflow",id:item.resume,title:tr("恢复 · ","Resume · ")+item.template},item.material||"");
              document.getElementById("lab-close").click();
            }catch(e){status.textContent=String(e);}
          }));
        }
        card.append(button("discard",tr("删除本条恢复记录","Discard checkpoint"),()=>{
          if(confirm(tr("删除此恢复记录？原回执和已发生的调用保留。","Discard checkpoint? Receipts and prior calls remain.")))request("discard");
        }));
      }
      items.append(card);
    }
    return update();
  },
});
