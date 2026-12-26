"use strict";

window.OmicFlowLab.register({
  id:"graph", title:["知识图谱","Knowledge graph"],
  mount(root,{tr,invoke,active,beforeLeave,projectPath,sessionId,signal}) {
    const kinds={
      paper:tr("论文","Paper"), dataset:tr("数据集","Dataset"), method:tr("方法","Method"),
      experiment:tr("实验","Experiment"), metric:tr("指标","Metric"), search:tr("检索","Search"),
      claim:tr("文献解读","Interpretation"), hypothesis:tr("假设","Hypothesis"),
      prediction:tr("预测","Prediction"), plan:tr("验证计划","Plan"), finding:tr("观测结论","Finding"),
      notice:tr("变更","Notice"), passage:tr("论文来源","Paper source")
    };
    const verbs={
      supports:tr("支持引文","Supporting quote"), contradicts:tr("相反引文","Contrary quote"),
      lists:tr("收录","Lists"), measured:tr("测得","Measured"), uses:tr("使用","Uses"),
      proposes:tr("提出","Proposes"), interprets:tr("解读","Interprets"), identifier:tr("同一标识","Shared ID"),
      basis:tr("依据","Based on"), flags:tr("涉及","Affects"), manual:tr("人工关联","Manual"),
      repository:tr("仓储关联","Repository link"), declared:tr("本地声明","Local declaration"),
      contains:tr("归档来源","Archived source")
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
    const reload=btn("refresh",tr("刷新","Refresh"),()=>data?.round?scope(data.round):read());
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
      focus.append(card);
      if(!data.round)focus.append(annotate(n));
      focus.append(controls);
      if(!adjacent.length)focus.append(note(tr("本页没有直接关联。","No links on this page.")));
      linksPage=Math.min(linksPage,Math.max(0,Math.ceil(adjacent.length/per)-1));
      for(const e of adjacent.slice(linksPage*per,(linksPage+1)*per)) focus.append(edgeCard(e));
      if(adjacent.length>per)focus.append(pager(linksPage,per,adjacent.length,i=>{linksPage=i;detail();}));
    }
    function scope(round) {
      if(!writing && leave())send(round?{action:"scope",study:data.study,round}:{action:"read"});
    }
    function questions() {
      const picker=el("select");
      picker.name="scope";
      picker.setAttribute("aria-label",tr("图谱范围","Graph scope"));
      picker.add(new Option(tr("全部课题节点","All study nodes"),""));
      for(const n of data.rounds||[])picker.add(new Option(tr("第 "+n+" 轮 · 纳入论文","Included papers · round "+n),n));
      picker.value=data.round||"";
      picker.onchange=()=>{
        const next=Number(picker.value);
        picker.value=data.round||"";
        scope(next);
      };
      const box=group("lab-panel lab-stack graph-questions",row(el("strong",tr("图谱问答","Ask the graph")),picker));
      if(!data.round) {
        box.append(note(data.rounds?.length?tr("选择一轮纳入论文，查看论文与来源并在原文中提问。","Choose a screening round to ask about its included papers and sources."):
          tr("请先在文献筛选中纳入论文，再刷新图谱。","Include papers in a screening round first, then refresh.")));
        return box;
      }
      box.append(note(tr("可用论文 "+data.included+" 篇 · 可读来源 "+data.readable+" 份 · 已跳过 "+data.blocked+" 篇待核论文",
        data.included+" eligible papers · "+data.readable+" readable sources · "+data.blocked+" papers withheld")));
      const question=el("input"), answers=group("lab-stack graph-answers");
      question.name="question";
      question.maxLength=240;
      question.placeholder=tr("输入问题或原文关键词","Question or keywords from the papers");
      question.setAttribute("aria-label",question.placeholder);
      const ask=btn("ask",tr("查找原文回答","Find answers"),()=>submit(false));
      const evaluate=btn("evaluate",tr("保存标注并评估","Save labels and evaluate"),()=>submit(true));
      const roles={support:tr("支持","Support"),counter:tr("反证","Counterevidence"),condition:tr("适用条件","Conditions")};
      const judgments=new Map();
      const panel=el("details","","graph-recall");
      const history=el("select"), papers=el("select"), role=el("select"), chosen=group("lab-stack");
      for(const [field,name,label] of [[history,"judgments",tr("已有标注","Saved labels")],
          [papers,"expected",tr("应命中的论文","Expected paper")],[role,"role",tr("证据类别","Evidence role")]]) {
        field.name=name;field.setAttribute("aria-label",label);
      }
      for(const id of entries) if(data.nodes[id].kind==="paper"){
        const p=data.nodes[id];
        papers.add(new Option(p.title+" · "+(p.detail||id),id));
      }
      for(const [id,label] of Object.entries(roles))role.add(new Option(label,id));
      const stale=note("");
      function options(){
        history.replaceChildren(new Option(tr("新建标注","New labels"),""));
        for(const item of data.labels?.current||[])history.add(new Option("#"+item.id+" · "+item.question,item.id));
        stale.hidden=!data.labels?.stale;
        stale.textContent=tr("范围变化或标注失效，请重新核对。已隐藏 ","Recheck changed or unavailable scopes. Hidden ")+(data.labels?.stale||0);
      }
      function labels(){
        chosen.replaceChildren();
        for(const [id,key] of judgments) {
          const p=data.nodes[id];
          chosen.append(row(el("strong",roles[key]),el("span",p.title),note(p.detail||id),
            btn("remove-label",tr("移除","Remove"),()=>{judgments.delete(id);labels();})));
        }
        reset();
      }
      history.onchange=()=>{
        const item=data.labels?.current.find(v=>String(v.id)===history.value);
        question.value=item?.question||"";
        judgments.clear();
        for(const e of item?.expected||[])judgments.set(e.paper,e.role);
        labels();
      };
      const mark=btn("label",tr("标注 / 改类","Label or change role"),()=>{
        if(!papers.value)return;
        judgments.set(papers.value,role.value);
        labels();
      });
      mark.disabled=!papers.length;
      panel.append(el("summary",tr("召回率与遗漏反证","Recall and missed counterevidence")),
        group("lab-stack",note(tr("先标注本题应找到的论文。分母仅为人工标注集。按命中论文原顺序作对照，最近 30 份标注保存在当前会话。",
          "Label expected papers first. Recall uses only these labels. Compare with the original order of matches. Shows 30 recent labels in this session.")),
        history,stale,papers,row(role,mark),chosen,evaluate));
      function showRecall(result){
        const rr=result.first?(1/result.first).toFixed(3):"0";
        const card=group("lab-panel lab-stack graph-scores",el("strong",tr("首次正确命中 ","First relevant rank ")+(result.first||"—")+" · RR "+rr));
        for(const [key,label] of Object.entries({overall:tr("全部","All"),...roles})){
          const scores=result[key];
          const format=counts=>counts.map((n,i)=>"@"+[1,3,6][i]+" "+n+"/"+scores.count).join(" · ");
          const line=group("lab-stack",el("strong",label));
          line.dataset.metric=key;
          if(scores.count)line.append(el("span",tr("检索 ","Retrieved ")+format(scores.found)),note(tr("原顺序 ","Original ")+format(scores.original)));
          else line.append(note(tr("未标注，无法计算","No labels, not scored")));
          card.append(line);
        }
        const misses=result.papers.filter(p=>!p.rank||p.rank>6);
        card.append(el("strong",tr("前六篇遗漏 ","Missed in top six ")+misses.length));
        for(const p of misses)card.append(row(el("span",roles[p.role],p.role==="counter"?"lab-error":""),
          btn("missed",p.title+" · "+(p.rank?"#"+p.rank:tr("未命中","No match")),()=>select(p.paper))));
        answers.append(card);
      }
      options();
      answers.setAttribute("aria-live","polite");
      let ticket=0;
      function reset() {
        ticket++;
        answers.replaceChildren();
        ask.disabled=!data.readable||!question.value.trim();
        evaluate.disabled=!question.value.trim()||!judgments.size;
      }
      question.oninput=()=>{history.value="";reset();};
      question.onkeydown=e=>{if(e.key==="Enter"&&!e.isComposing)ask.click();};
      reset();
      async function submit(scoring) {
        const token=++ticket, version=generation;
        const current=()=>active()&&version===generation&&token===ticket;
        const request={action:"ask",study:data.study,round:data.round,revision:data.revision,question:question.value.trim()};
        if(scoring) {
          request.action="evaluate";
          request.expected=[...judgments].map(([paper,role])=>({paper,role}));
        }
        ask.disabled=evaluate.disabled=true;
        answers.replaceChildren(note(tr("复核范围与原文中…","Checking scope and sources…")));
        try {
          const result=await invoke("research_graph",{projectPath,sessionId,request});
          if(!current())return;
          if(result.study!==data.study||result.round!==data.round||result.revision!==data.revision) {
            throw Error(tr("范围已变化，请刷新。","The scope has changed. Refresh and retry."));
          }
          answers.replaceChildren(note(result.total?
            tr("命中 "+result.total+" 篇，展示 "+result.answers.length+" 条原文摘录。请核对上下文。",result.total+" papers matched. Showing "+result.answers.length+" extracts. Check the context."):
            tr("纳入范围内没有匹配的原文。","No matching text in the included sources.")));
          if(scoring) {data.labels=result.labels;options();showRecall(result.recall);}
          for(const hit of result.answers) {
            const source=data.nodes[hit.source], paper=data.nodes[hit.paper];
            if(!paper||!source||source.digest!==hit.digest||source.version!==hit.version||source.locator!==hit.locator) {
              throw Error(tr("来源已变化，请刷新。","The source changed. Refresh and retry."));
            }
            const go=btn("source",tr("查看来源","View source"),()=>select(hit.source));
            const page=hit.page?" · p. "+hit.page:"";
            answers.append(group("lab-panel lab-stack",el("strong",paper.title),el("blockquote",hit.quote),
              row(go,note("v"+hit.version+" · "+hit.locator+page)),el("code","SHA-256 "+hit.digest)));
          }
        } catch(error) {
          if(current())answers.replaceChildren(el("p",String(error),"lab-error"));
        } finally {
          if(current()) {
            ask.disabled=!data.readable;
            evaluate.disabled=!judgments.size;
          }
        }
      }
      box.append(note(tr("离线匹配摘要和原文片段，每篇最多一条，最多展示六篇。题录不作证据。",
        "Offline matching of abstracts and excerpts, one passage per paper, up to six papers. Metadata alone is not evidence.")),
        row(question,ask),panel,answers);
      return box;
    }
    function render() {
      const header=row(el("h3",tr("知识图谱","Knowledge graph")),reload);
      panel.replaceChildren(header);
      if(!data.study) {
        panel.append(note(tr("请先在课题工作台选择课题。","Select a study at the desk first.")));
        return;
      }
      header.append(note(data.title+" · "+entries.length+tr(" 个节点"," nodes")+" · "+data.edges.length+tr(" 条关系"," edges")));
      panel.append(questions());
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
      writing=request.action==="link"||request.action==="unlink";
      if(writing)Object.assign(request,{study:data.study,revision:data.revision,before:data.before});
      const switching=request.action==="scope"||data?.round;
      if(switching)panel.replaceChildren();
      panel.inert=true;
      status.className="lab-muted";
      status.textContent=tr("核对归档中…","Checking archived records…");
      try {
        const result=await invoke("research_graph",{projectPath,sessionId,request});
        if(!active()||token!==generation)return;
        if(data?.study!==result.study||data?.before!==result.before||data?.round!==result.round) {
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
        if(switching)panel.replaceChildren(btn("retry-scope",tr("重试","Retry"),()=>send(request)),
          btn("exit-scope",tr("查看全部课题节点","All study nodes"),()=>read()));
        else if(!data)panel.replaceChildren(reload);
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
