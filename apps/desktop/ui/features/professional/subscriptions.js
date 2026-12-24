"use strict";

window.OmicFlowLab.register({
  id:"subscriptions",
  title:["科研动态订阅","Research alerts"],
  mount(root,ctx) {
    const {tr,projectPath,sessionId,active,invoke}=ctx;
    const scope={projectPath,sessionId};
    const el=(tag,text="",className="")=>Object.assign(document.createElement(tag),{textContent:text,className});
    const note=text=>el("p",text,"lab-muted");
    const row=()=>el("div","","lab-row");
    const panel=()=>el("article","","lab-panel lab-stack");
    const date=seconds=>new Date(seconds*1000).toLocaleString();
    const create=panel(), list=el("div","","lab-stack"), status=el("p");
    status.role="status";
    root.classList.add("lab-stack");
    root.append(create,status,list);
    let busy=false;
    async function run(task) {
      if (busy || !active()) return;
      busy=true;
      status.className="lab-muted";
      status.textContent=tr("正在处理…","Working…");
      root.setAttribute("aria-busy","true");
      try {
        const entries=await task();
        if (!active()) return;
        if (Array.isArray(entries)) render(entries);
        status.textContent="";
      } catch(e) {
        if (active()) {
          status.className="lab-error";
          status.textContent=String(e);
          status.scrollIntoView({block:"nearest"});
        }
      } finally {
        root.removeAttribute("aria-busy");
        busy=false;
      }
    }
    function button(label,action,task,primary=false) {
      const b=el("button",label,primary?"lab-primary":"");
      b.type="button";
      b.dataset.action=action;
      b.onclick=()=>run(task);
      return b;
    }
    const change=data=>invoke("manage_research_subscription",{...scope,change:data});
    function sourceLink(parent,kind,id) {
      if (!id) return;
      parent.append(button(kind.toUpperCase()+" "+id,"open",()=>kind==="doi"?
        invoke("open_literature_doi",{doi:id}):invoke("open_pubmed_record",{pmid:id})));
    }
    const names={
      baseline:tr("首次快照","Initial snapshot"),new:tr("新增命中","New match"),
      retraction:tr("撤稿或撤回","Retraction or withdrawal"),correction:tr("更正或补充","Correction or addendum"),
      concern:tr("关注声明","Expression of concern"),notice:tr("出版变更","Publisher update"),
      changed:tr("题录或通知有变","Metadata or notice changed"),
    };
    function alertCard(event) {
      const {paper,kind,created,impact}=event;
      const c=panel();
      c.dataset.event=kind;
      const header=row();
      header.append(el("strong",names[kind],paper.notices.length?"lab-error":""),note(date(created)));
      const ids=row();
      sourceLink(ids,"doi",paper.doi);
      sourceLink(ids,"pmid",paper.pmid);
      c.append(header,el("p",paper.title||tr("题名缺失","Title unavailable")),ids);
      for (const notice of paper.notices) {
        const r=row();
        r.append(el("span",names[notice.kind]));
        sourceLink(r,"doi",notice.doi);
        if (!notice.doi) r.append(note(tr("请到原始题录核对通知","Verify the notice with the original record")));
        c.append(r);
      }
      if (impact.length) c.append(el("p",tr("关联档案 ","Related records ")+
        impact.map(v=>tr("课题 ","Study ")+v.study+" · v"+v.version).join(" / ")));
      if (event.sections?.length) c.append(el("p",tr("关联稿件版本 ","Manuscript revision ")+event.revision+
        tr("，章节 "," · sections ")+event.sections.join(", ")));
      if (event.manuscript_unavailable)
        c.append(note(tr("稿件完整性未通过，引用关系待核对。","Manuscript integrity could not be verified. Check citations manually.")));
      if (!impact.length && !event.sections?.length && !event.manuscript_unavailable)
        c.append(note(tr("检查范围内未定位到相同标识符。","No matching identifiers in the checked records.")));
      return c;
    }
    function subscription(item) {
      const {id,paused,term,kind}=item;
      const c=panel(), actions=row();
      c.append(el("h3",(kind==="query"?tr("检索式","Query"):kind.toUpperCase())+" · "+term));
      const when=paused?tr("已暂停","Paused"):item.running?tr("正在检查","Checking"):
        tr("下次检查 ","Next check ")+date(item.next_check);
      c.append(note([tr("间隔 ","Every ")+item.interval_hours+" h",when,item.checked?
        tr("上次成功 ","Last success ")+date(item.checked):tr("尚无成功检查","No successful check yet")].join(" · ")));
      if (item.error) c.append(el("p",item.error,"lab-error"));
      const check=button(tr("立即检查","Check now"),"check",()=>invoke("check_research_subscription",{...scope,id}));
      check.disabled=paused || item.running;
      const confirmation=row();
      confirmation.hidden=true;
      confirmation.append(el("strong",tr("删除此订阅及其本地动态记录？","Delete this alert and its local history?")),
        button(tr("确认删除","Delete history"),"confirm-delete",()=>change({action:"delete",id})),
        button(tr("取消","Cancel"),"cancel",()=>{confirmation.hidden=true;}));
      actions.append(check,button(paused?tr("恢复","Resume"):tr("暂停","Pause"),paused?"resume":"pause",
        ()=>change({action:"pause",id,paused:!paused})),
        button(tr("删除","Delete"),"delete",()=>{confirmation.hidden=false;}));
      c.append(actions,confirmation);
      if (item.updates.length) {
        c.append(alertCard(item.updates[0]));
        if (item.updates.length>1) {
          const history=el("details"), stack=el("div","","lab-stack");
          history.append(el("summary",tr("其他记录 ","More records ")+(item.updates.length-1)),stack);
          stack.append(...item.updates.slice(1).map(alertCard));
          c.append(history);
        }
      } else if (item.checked) c.append(note(tr("暂无命中。","No matches to date.")));
      return c;
    }
    function render(items) {
      list.replaceChildren(...items.map(subscription));
      if (!items.length) {
        const empty=note(tr("此项目会话尚未订阅科研动态。","No alerts for this project session."));
        empty.dataset.empty="true";
        list.append(empty);
      }
    }
    const refresh=()=>invoke("research_subscriptions",scope);
    const head=row();
    head.append(el("h3",tr("订阅公开题录","Watch public records")),button(tr("刷新记录","Refresh history"),"reload",refresh));
    const inputs=row();
    function field(labelText,name,options) {
      const label=el("label",labelText);
      const box=el(options?"select":"input");
      box.name=name;
      for (const [value,label] of options||[]) box.add(new Option(label,value));
      label.append(box);
      inputs.append(label);
      return box;
    }
    const kind=field(tr("类型","Type"),"kind",[["query",tr("公开检索式","Public query")],["doi","DOI"],["pmid","PMID"]]);
    const term=field(tr("检索词或编号","Query or identifier"),"term");
    const interval=field(tr("检查周期","Frequency"),"interval",[
      [24,tr("每日","Daily")],[6,tr("每 6 小时","Every 6 hours")],[168,tr("每周","Weekly")],
    ]);
    const submit=button(tr("订阅并定期联网检查","Subscribe and check online"),"subscribe",async()=>{
      const value=term.value.trim();
      if (!value) throw Error(tr("请填写公开检索词或编号。","Enter a public query or identifier."));
      const rows=await change({action:"create",term:value,kind:kind.value,interval_hours:Number(interval.value)});
      if (active() && term.value.trim()===value) term.value="";
      return rows;
    },true);
    create.append(head,inputs,
      note(tr("只发送公开检索式或标识符。Crossref 按发表日期查最近 10 条，或核查指定 DOI。PMID 先发往 OpenAlex，再将匹配的 DOI 发往 Crossref。请勿填写私有信息。",
        "Crossref checks the latest 10 matches by publication date or one DOI. PMID checks use OpenAlex and send the matching DOI to Crossref. Use public terms only.")),
      note(tr("桌面运行时持续检查，切换会话后仍生效。首次检查建立快照，保留最近 20 条动态。缺少变更通知不能排除撤稿或更正。",
        "Checks continue while the desktop app runs, even after switching sessions. The first check sets a baseline. The latest 20 events are kept. Missing notices do not rule out corrections or retractions.")),
      note(tr("按标识符匹配检查时本会话最近 100 份文献与发现档案及项目最新稿件。请人工核对来源并在课题中登记变更。",
        "Matches identifiers against the 100 latest literature and discovery records in this session and the latest project manuscript at check time. Verify notices before recording changes in Studies.")),
      submit);
    return run(refresh);
  },
});
