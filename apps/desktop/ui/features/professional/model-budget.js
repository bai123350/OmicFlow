"use strict";
window.OmicFlowLab.register({
  id:"model-budget",title:["模型额度","Request budget"],
  mount(root,{projectPath,tr,invoke,active}){
    const make=(tag,text)=>{
      const el=document.createElement(tag);
      if(text!=null)el.textContent=text;
      return el;
    };
    const button=(action,text,click)=>{
      const el=make("button",text);
      el.type="button";el.dataset.action=action;el.onclick=click;
      return el;
    };
    const status=make("p"),body=make("div");
    status.setAttribute("role","status");
    body.className="lab-stack";
    root.append(make("h3",tr("项目每日模型请求数","Daily model requests per project")),
      make("p",tr("按本机日期统计同一数据库中本项目的所有会话，含远程请求、重试、工作流和交叉审查。默认不限。已预留组仍可使用原额度。","Local date, all sessions of this project in this database, including remote requests, retries, templates and reviews. Unlimited by default. Existing reservations remain valid.")),
      status,body);
    let pending=false;
    async function request(payload={action:"read"}){
      if(!active()||pending)return;
      pending=true;
      status.textContent=tr("核对中…","Checking…");
      try{
        const info=await invoke("project_model_budget",{projectPath,request:payload});
        if(!active())return;
        render(info);status.textContent="";
      }catch(e){if(active())status.textContent=String(e);}
      finally{pending=false;}
    }
    function render(info){
      const {day,limit,sent,reserved}=info;
      const available=limit==null?tr("无限制","Unlimited"):String(Math.max(0,limit-sent-reserved))+" / "+limit;
      const label=make("label",tr("每日上限 ","Daily limit "));
      const value=make("input");
      value.type="number";value.name="limit";value.min="1";value.max="4294967295";value.required=true;
      value.value=limit??"";
      label.append(value);
      body.replaceChildren(make("strong",day+tr(" · 剩余 "," · Remaining ")+available),label,
        button("set",tr("设置每日上限","Set limit"),()=>{if(value.reportValidity())request({action:"set",limit:value.valueAsNumber});}),
        button("refresh",tr("刷新","Refresh"),()=>request()));
      if(limit!=null)body.append(button("disable",tr("关闭上限","Disable limit"),()=>{
        if(confirm(tr("关闭本项目每日模型请求上限？","Remove the project's daily request limit?")))request({action:"disable"});
      }));
      const table=make("table");
      for(const [label,count] of [
        [tr("预留未发出","Reserved"),reserved],[tr("已发出合计","Total sent"),sent],
        [tr("已发出待回执","Awaiting receipt"),info.dispatched],[tr("已结算","Settled"),info.settled],
        [tr("未确认","Unconfirmed"),info.unconfirmed],[tr("估计输入 Token","Estimated input tokens"),info.estimated],
        [tr("实报输入 Token","Reported input tokens")+" ("+info.input_reports+"/"+sent+")",info.input],
        [tr("实报输出 Token","Reported output tokens")+" ("+info.output_reports+"/"+sent+")",info.output],
      ]){
        const row=table.insertRow();
        row.append(make("th",label),make("td",count??tr("未知","Unknown")));
      }
      body.append(table,make("p",tr("估计按每 4 字节请求正文折算 1 Token，与服务端实报分列。未确认和待回执请求占用额度，不会自动重发或退款。","Estimate uses one token per four request bytes. Missing provider counts are unknown. Pending and unconfirmed requests count against the limit without automatic retries or refunds.")));
      for(const hold of info.holds)body.append(button("release",tr("释放未发出预留 ","Release unsent slots ")+hold.remaining+" · "+hold.id,()=>{
        if(confirm(tr("释放此组未发出的预留？仍在执行的组将无法再使用这些名额。","Release this group's unused slots? Active members will lose those slots.")))request({action:"release",reservation:hold.id});
      }));
    }
    return request();
  },
});
