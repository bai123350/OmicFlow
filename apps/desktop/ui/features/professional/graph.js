"use strict";

window.OmicFlowLab.register({
  id:"graph", title:["知识图谱","Knowledge graph"],
  mount(root,{tr,invoke,active,beforeLeave,projectPath,sessionId,signal}) {
    const kinds={
      paper:tr("论文","Paper"), dataset:tr("数据集","Dataset"), method:tr("方法","Method"),
      experiment:tr("实验","Experiment"), metric:tr("指标","Metric"), search:tr("检索","Search"),
      claim:tr("文献解读","Interpretation"), hypothesis:tr("假设","Hypothesis"),
      prediction:tr("预测","Prediction"), plan:tr("验证计划","Plan"), finding:tr("观测结论","Finding"),
      notice:tr("变更","Notice")
    };
    const verbs={
      supports:tr("支持引文","Supporting quote"), contradicts:tr("相反引文","Contrary quote"),
      lists:tr("收录","Lists"), measured:tr("测得","Measured"), uses:tr("使用","Uses"),
      proposes:tr("提出","Proposes"), interprets:tr("解读","Interprets"), identifier:tr("同一标识","Shared ID"),
      basis:tr("依据","Based on"), flags:tr("涉及","Affects"), manual:tr("人工关联","Manual"),
      repository:tr("仓储关联","Repository link"), declared:tr("本地声明","Local declaration")
    };
    const el=(tag,text="",className="")=>Object.assign(document.createElement(tag),{textContent:text,className});
    const note=text=>el("p",text,"lab-muted");
    const group=(cls,...nodes)=>{
      const b=el("div","",cls);
      b.append(...nodes);
      return b;
    };
    const row=(...nodes)=>group("lab-row",...nodes);
    function btn(name,label,fn) {
      const b=el("button",label);
      b.type="button";
      b.dataset.action=name;
      b.onclick=fn;
      return b;
    }
    const status=el("p","","lab-muted"), panel=group("lab-stack");
    status.setAttribute("role","status");
    root.classList.add("lab-stack");
    root.append(status,panel);
    const reload=btn("refresh",tr("刷新","Refresh"),()=>read());
    const query=el("input");
    query.name="search";
    query.type="search";
    query.placeholder=tr("名称、数值、DOI、版本号…","Title, value, DOI, version…");
    query.setAttribute("aria-label",tr("查找节点","Find nodes"));
    const type=el("select");
    type.name="type";
    type.setAttribute("aria-label",tr("节点类型","Node type"));
    const only=el("input");
    only.type="checkbox";
    only.name="warnings";
    const toggle=el("label","","lab-row");
    toggle.append(only,tr("仅待核","Needs review"));
    const results=group("graph-results"), focus=group("graph-focus lab-stack");
    const reason=el("input");
    reason.name="reason";
    reason.maxLength=256;
    reason.placeholder=tr("记录关联理由","Reason for this link");
    reason.setAttribute("aria-label",reason.placeholder);

    let data, entries=[], visible=[], selected, anchor, page=0, linksPage=0, trail=[], generation=0, writing=false;
    const batch=12, per=7;
    const leave=()=>!reason.value.trim() || window.confirm(tr("放弃未保存的关联理由？","Discard the unsaved reason?"));
    beforeLeave(()=>!writing && leave());

    function label(id) {
      const n=data.nodes[id];
      return kinds[n.kind]+" · v"+n.version;
    }
    function tag(id) {
      const n=data.nodes[id];
      const t=el("span",label(id)+(n.warning?tr(" · 待核"," · Review"):""),"graph-tag");
      t.dataset.kind=n.kind;
      if(n.warning)t.classList.add("lab-error");
      return t;
    }
    function select(id,back=false) {
      if(!id||!data.nodes[id]||selected===id) return;
      if(!back && selected)trail.push(selected);
      if(trail.length>80)trail.shift();
      if(back)trail.pop();
      selected=id;
      linksPage=0;
      let i=visible.indexOf(id);
      if(i<0) {
        resetFilters();
        visible=entries;
        i=visible.indexOf(id);
      }
      page=Math.floor(i/batch);
      list();
      detail();
      focus.scrollIntoView({block:"nearest"});
    }
    function pager(current,size,total,change) {
      const prev=btn("previous",tr("上一页","Previous"),()=>change(current-1));
      const next=btn("next",tr("下一页","Next"),()=>change(current+1));
      const pages=Math.ceil(total/size);
      prev.disabled=current===0;
      next.disabled=current+1>=pages;
      return row(prev,note((current+1)+" / "+pages),next);
    }
    function list() {
      results.replaceChildren(note(tr("匹配 ","Found ")+visible.length));
      for(const id of visible.slice(page*batch,(page+1)*batch)) {
        const n=data.nodes[id];
        const b=btn("node","",()=>select(id));
        b.dataset.id=id;
        b.className="graph-node";
        b.setAttribute("aria-pressed",String(id===selected));
        b.append(tag(id),el("span",n.title||n.locator));
        b.title=n.title+" · "+n.locator;
        results.append(b);
      }
      if(visible.length>batch)results.append(pager(page,batch,visible.length,n=>{page=n;list();}));
    }
    function resetFilters() {
      type.value=query.value="";
      only.checked=false;
    }
    function filter() {
      const term=query.value.trim().toLowerCase();
      visible=entries.filter(id=>{
        const n=data.nodes[id];
        return (!type.value||n.kind===type.value) && (!only.checked||n.warning) &&
          (!term||[id,n.title,n.detail,n.digest,n.locator,n.warning].some(t=>t.toLowerCase().includes(term)));
      });
      if(!visible.includes(selected)) {
        selected=visible[0]; linksPage=0; trail=[];
      }
      page=Math.max(0,Math.floor(visible.indexOf(selected)/batch));
      list(); detail();
    }
    type.onchange=only.onchange=query.oninput=filter;
    function annotate(n) {
      if(!anchor) {
        const pin=btn("pin",tr("从这里建立关联","Start a link here"),()=>{anchor=selected;detail();});
        pin.disabled=!!n.warning;
        return row(pin);
      }
      const cancel=btn("cancel",tr("取消关联","Cancel link"),()=>{
        if(!leave())return;
        reason.value=""; anchor=null; detail();
      });
      const submit=btn("link",tr("保存人工关联","Save link"),()=>{
        if(!reason.value.trim()){reason.focus();return;}
        send({action:"link",from:anchor,to:selected,note:reason.value.trim()});
      });
      submit.disabled=selected===anchor||!!n.warning;
      return group("lab-panel lab-stack",
        el("strong",data.nodes[anchor].title+" → "+(selected===anchor?tr("请选另一节点","Select another node"):n.title)),
        note(tr("人工备注只用于导航，不能替代引文或验证。","Manual notes guide navigation only. They cannot serve as evidence.")),
        row(reason,submit,cancel));
    }
    function edgeCard(edge) {
      const outgoing=edge.from===selected;
      const id=outgoing?edge.to:edge.from;
      const child=data.nodes[id];
      const go=btn("neighbor","",()=>select(id));
      go.dataset.id=id;
      go.className="graph-node";
      go.append(tag(id),el("strong",child.title||child.locator));
      const line=el("span",(outgoing?"→ ":"← ")+verbs[edge.kind],"graph-verb");
      line.dataset.kind=edge.kind;
      const item=group("graph-branch",line,go);
      if(edge.detail)item.append(note(edge.detail));
      if(edge.kind==="manual")item.append(btn("unlink",tr("移除人工关联","Remove link"),()=>{
        if(!leave()||!window.confirm(tr("仅移除此人工关联？不会改变档案。","Remove this manual link? The archive remains unchanged."))) return;
        send({action:"unlink",from:edge.from,to:edge.to});
      }));
      return item;
    }
    function detail() {
      focus.replaceChildren();
      if(!selected) {
        focus.append(note(tr("没有匹配节点。","No matching nodes.")));
        return;
      }
      const n=data.nodes[selected];
      const adjacent=data.edges.filter(e=>e.from===selected||e.to===selected);
      const card=group("lab-panel lab-stack graph-center",tag(selected),el("h4",n.title||n.locator));
      card.dataset.id=selected;
      if(n.warning)card.append(el("p",n.warning,"lab-error"));
      if(n.detail)card.append(el("p",n.detail));
      const source=el("details");
      source.append(el("summary",tr("归档定位","Archive location")+" · v"+n.version+" · "+n.locator),
        note(n.created),el("code","SHA-256 "+n.digest));
      card.append(source);
      const controls=row(note(tr("直接关联 ","Neighbors ")+adjacent.length));
      if(trail.length)controls.append(btn("back",tr("返回上个节点","Back to previous"),()=>select(trail.at(-1),true)));
      focus.append(card,annotate(n),controls);
      if(!adjacent.length)focus.append(note(tr("本页没有直接关联。","No links on this page.")));
      linksPage=Math.min(linksPage,Math.max(0,Math.ceil(adjacent.length/per)-1));
      for(const e of adjacent.slice(linksPage*per,(linksPage+1)*per)) focus.append(edgeCard(e));
      if(adjacent.length>per)focus.append(pager(linksPage,per,adjacent.length,i=>{linksPage=i;detail();}));
    }
    function render() {
      const header=row(el("h3",tr("知识图谱","Knowledge graph")),reload);
      panel.replaceChildren(header);
      if(!data.study) {
        panel.append(note(tr("请先在课题工作台选择课题。","Select a study at the desk first.")));
        return;
      }
      header.append(note(data.title+" · "+entries.length+tr(" 个节点"," nodes")+" · "+data.edges.length+tr(" 条关系"," edges")));
      if(data.next)header.append(btn("older",tr("更早版本","Older records"),()=>read(data.next)));
      if(data.before)header.append(btn("latest",tr("回到最新","Latest"),()=>read()));
      if(data.outside?.length) {
        const pairs=el("select");
        pairs.setAttribute("aria-label",tr("其他批次的人工关联","Manual links outside this batch"));
        for(const [i,[a,b]] of data.outside.entries())pairs.add(new Option("v"+a+" → v"+b,i));
        panel.append(row(pairs,btn("locate",tr("定位跨页人工关联","Find manual link across pages"),()=>{
          const pair=data.outside[pairs.value];
          if(leave())send({action:"read",before:Math.max(...pair)+1},pair);
        })));
      }
      if(data.hidden||data.unresolved)panel.append(el("p",
        tr("隐藏或损坏 ","Hidden or damaged ")+data.hidden+tr(" 项，跨页或无法定位的关系 "," · Outside this page or unresolved ")+data.unresolved,"lab-error"));
      panel.append(note(tr("箭头从当前节点指向对象，反向箭头表示其他节点指向当前节点。引文方向来自原解读，需核对原文。",
        "Arrows indicate direction relative to the focus. Verify interpreted quotations against their source.")));
      const types=new Set(entries.map(id=>data.nodes[id].kind)), saved=type.value;
      type.replaceChildren(new Option(tr("所有类型","All types"),""));
      for(const k of Object.keys(kinds))if(types.has(k))type.add(new Option(kinds[k],k));
      type.value=types.has(saved)?saved:"";
      panel.append(group("graph-filter lab-row",query,type,toggle),group("graph-layout",results,focus));
      filter();
    }
    function read(before) {
      if(!writing && leave())send({action:"read",before});
    }
    async function send(request,pair) {
      if(!active()||writing)return;
      const token=++generation;
      writing=request.action!=="read";
      if(writing)Object.assign(request,{study:data.study,revision:data.revision,before:data.before});
      panel.inert=true;
      status.className="lab-muted";
      status.textContent=tr("核对归档中…","Checking archived records…");
      try {
        const result=await invoke("research_graph",{projectPath,sessionId,request});
        if(!active()||token!==generation)return;
        if(data?.study!==result.study||data?.before!==result.before) {
          selected=null; resetFilters();
        }
        trail=[]; anchor=null; reason.value=""; linksPage=0;
        data=result;
        entries=Object.keys(data.nodes).sort((a,b)=>data.nodes[b].version-data.nodes[a].version);
        if(pair) {
          const edge=data.edges.find(e=>e.kind==="manual"&&data.nodes[e.from].version===pair[0]&&data.nodes[e.to].version===pair[1]);
          if(edge) {
            selected=edge.from;
            const adjacent=data.edges.filter(e=>e.from===selected||e.to===selected);
            linksPage=Math.floor(adjacent.indexOf(edge)/per);
          }
        }
        render();
        status.textContent="";
      } catch(error) {
        if(!active()||token!==generation)return;
        status.className="lab-error";
        status.textContent=String(error);
        if(!data)panel.replaceChildren(reload);
      } finally {
        if(active()&&token===generation)panel.inert=writing=false;
      }
    }
    document.addEventListener("kagent:study-changed",()=>{
      if(!active())return;
      ++generation; writing=false; data=null; selected=null; anchor=null;
      reason.value=""; panel.replaceChildren(); read();
    },{signal});
    return read();
  }
});
