"use strict";

window.OmicFlowLab.register({
  id:"screening", title:["文献批筛","Screening"],
  mount(root,{tr,active,invoke,projectPath,sessionId,beforeLeave,options}) {
    const labels={
      include:tr("纳入","Include"), exclude:tr("排除","Exclude"),
      review:tr("待核","Review"), pending:tr("待筛","Pending")
    };
    const levels={bibliography:tr("题录","Record"),abstract:tr("摘要","Abstract"),full_text:tr("全文摘录","Full text excerpt")};
    const el=(tag,text="",className="")=>Object.assign(document.createElement(tag),{textContent:text,className});
    const note=text=>el("p",text,"lab-muted");
    function group(cls,...children) {
      const div=el("div","",cls);
      div.append(...children);
      return div;
    }
    const row=(...items)=>group("lab-row",...items);
    function button(action,label,run,primary=false) {
      const b=el("button",label,primary?"lab-primary":"");
      b.dataset.action=action;
      b.type="button";
      b.onclick=run;
      return b;
    }
    function field(title,input) {
      const label=el("label",title);
      label.append(input);
      return label;
    }
    function menu(name,title,choices) {
      const select=el("select");
      select.name=name;
      select.setAttribute("aria-label",title);
      for(const [value,text] of choices) select.add(new Option(text,value));
      return select;
    }
    const status=el("p","","lab-muted");
    status.setAttribute("role","status");
    const panel=group("lab-stack");
    root.classList.add("lab-stack");
    root.append(status,panel);
    let data, busy=false, pinned=options?.version, criteriaChanged=false, decisionChanged=false;
    let page=0, search="", filter="all", suggestion="all", order="original";
    const overwrite=(keep="")=>((!criteriaChanged||keep==="criteria")&&(!decisionChanged||keep==="decision")) ||
      window.confirm(tr("放弃未保存的筛选修改？","Discard unsaved screening edits?"));
    beforeLeave(()=>!busy&&overwrite());
    const read=(round,study)=>run({action:"read",...(round?{round}:{})},study);
    function report(text,error=false) {
      status.className=error?"lab-error":"lab-muted";
      status.textContent=text;
      if(text&&active()) status.scrollIntoView({block:"nearest"});
    }
    async function run(request,expectedStudy) {
      if(!active()||busy) return;
      const {action}=request;
      if(action!=="export"&&!overwrite(["create","extend"].includes(action)?"criteria":action==="decide"?"decision":"")) return;
      if(action!=="read") {
        Object.assign(request,{study:data.study,revision:data.revision});
        if(action!=="create") request.round=data.current.round;
      }
      busy=panel.inert=true;
      report(tr("正在读取本地档案…","Reading local records…"));
      try {
        const result=await invoke("study_screening",{projectPath,sessionId,request});
        if(!active()) return;
        if(expectedStudy!=null&&result.study!==expectedStudy)
          throw Error(tr("课题已切换，请重新读取当前课题。","Study changed. Reload the current study."));
        if(action==="export") {report(tr("已导出 ","Exported ")+result.path);return;}
        if(data?.current?.round!==result.current?.round||data?.study!==result.study) {
          filter=suggestion="all"; search=""; order="original"; page=0;
        } else if(order==="priority"&&action==="decide") page=0;
        criteriaChanged=decisionChanged=false;
        data=result;
        report("");
        render();
      } catch(error) {
        if(active()) {
          report(String(error),true);
          if(!data) panel.replaceChildren(button("reload",tr("重试","Retry"),()=>read()));
        }
      } finally {busy=panel.inert=false;}
    }
    function setup(current) {
      const box=el("details","","lab-panel");
      box.open=!current||pinned!=null;
      box.append(el("summary",current?tr("检索快照与筛选标准","Search snapshots and criteria"):tr("锁定首轮筛选标准","Lock first-round criteria")));
      const selected=new Set(current?.versions||[]);
      const matches=selected.has(pinned)||data.snapshots.some(s=>s.version===pinned);
      if(matches) selected.add(pinned);
      else if(pinned!=null) report(tr("本课题中没有这份可筛选的快照。请核对课题和版本。","Snapshot unavailable. Check the selected study and version."),true);
      const initial=new Set(selected);
      const list=group("screen-snapshots");
      const panel=group("lab-stack",list);
      const include=el("textarea"),exclude=el("textarea");
      for(const [name,area] of [["include",include],["exclude",exclude]]) {
        area.value=current?.[name]||"";
        area.name=name;
        area.rows=2;
        area.oninput=refresh;
      }
      const additions=()=>[...selected].filter(id=>!current?.versions.includes(id));
      const extend=button("extend",tr("补入新快照","Add snapshots"),()=>run({action:"extend",versions:additions()}));
      const create=button("create",current?tr("锁定新一轮","Start new round"):tr("锁定并开始筛选","Lock and screen"),()=>run({
        action:"create",versions:[...selected],include:include.value.trim(),exclude:exclude.value.trim()
      }),true);
      const count=note("");
      function refresh() {
        criteriaChanged=include.value!==(current?.include||"")||exclude.value!==(current?.exclude||"")||
          initial.size!==selected.size||[...initial].some(id=>!selected.has(id));
        count.textContent=tr("已选 ","Selected ")+selected.size+" / 100";
        create.disabled=!include.value.trim()||!selected.size||selected.size>100;
        extend.disabled=current?.paused||!additions().length||selected.size>100||
          current?.versions.some(id=>!selected.has(id))||include.value!==current?.include||exclude.value!==current?.exclude;
      }
      // The archive picker lists the latest revision of each search only.
      // A prior round may still pin a superseded revision of that same search.
      const prior=(current?.versions||[]).filter(id=>!data.snapshots.some(s=>s.version===id))
        .map(version=>({version,question:tr("本轮已锁定的历史快照","Earlier snapshot pinned to this round")}));
      for(const item of [...prior,...data.snapshots]) {
        const check=el("input");
        check.type="checkbox";
        check.dataset.version=item.version;
        check.checked=selected.has(item.version);
        check.onchange=()=>{
          if(check.checked) selected.add(item.version);
          else selected.delete(item.version);
          refresh();
        };
        const label=el("label","","screen-option");
        const name="v"+item.version+" · "+item.question+(item.count==null?"":" ("+item.count+")");
        const caption=el("span",name);
        if(item.digest) caption.title=item.created+" · SHA-256 "+item.digest;
        label.append(check,caption);
        if(item.version===pinned) label.append(el("strong",tr("本批","This batch")));
        list.append(label);
      }
      if(current) panel.append(note(tr("补筛沿用本轮的快照、标准与人工决定。更改标准或移除快照时请新建一轮，旧轮次将变为只读。",
        "Adding snapshots retains criteria and decisions. To change criteria or remove snapshots, start a new round. Previous rounds become read-only.")),extend);
      panel.append(group("screen-criteria",field(tr("纳入词 · 全部符合","Include · match all"),include),
        field(tr("排除词 · 任一符合","Exclude · match any"),exclude)),
        note(tr("每行一词，每组最多 32 个，每词最多 120 字。至少一个纳入词。关键词建议须人工复核。每轮最多 2,000 篇。",
          "One term per line, up to 32 per list and 120 characters per term. At least one inclusion term. Review suggestions manually. Up to 2,000 papers per round.")),
        row(create,count));
      refresh();
      box.append(panel);
      return box;
    }
    function tally(current) {
      const counts={pending:0,include:0,exclude:0,review:0};
      for(const paper of current.rows) counts[paper.decision]++;
      const total=current.rows.length, done=total-counts.pending;
      const bar=el("progress");
      bar.max=total||1; bar.value=done;
      bar.setAttribute("aria-label",tr("已人工处理","Manually reviewed"));
      const badges=row(el("strong",tr("人工处理 ","Reviewed ")+done+" / "+total));
      for(const [key,value] of Object.entries(counts)) {
        const badge=el("span",labels[key]+" "+value,"screen-badge");
        badge.dataset.count=key;
        badges.append(badge);
      }
      return group("lab-stack screen-summary",badges,bar);
    }
    function article(paper,check) {
      const item=el("article","","lab-stack lab-panel");
      item.dataset.paper=paper.id;
      const heading=el("label","","screen-option");
      heading.append(check,el("strong",paper.title));
      const user=el("span",tr("人工 · ","Decision · ")+labels[paper.decision],"screen-badge");
      user.dataset.decision=paper.decision;
      item.append(heading,row(user,el("span",tr("建议 · ","Suggested · ")+labels[paper.suggestion]),note(paper.reason)));
      if(paper.blocked) item.append(el("p",tr("来源失效或有变更，请核对后再纳入。","Source changed or unavailable. Verify before inclusion."),"lab-error"));
      if(paper.quote) item.append(el("blockquote",paper.quote));
      const sources=el("details");
      const invalid=paper.sources.filter(s=>s.blocked).length;
      sources.append(el("summary",tr("来源与原文 ","Sources ")+paper.sources.length+
        (invalid?tr(" · 已失效 "," · Flagged ")+invalid:"")));
      for(const url of paper.urls) sources.append(el("p",url));
      for(const s of paper.sources) {
        const source=el("details");
        const title=["v"+s.version,s.database,s.locator,levels[s.level]||s.level];
        if(s.page!=null) title.push(tr("页 ","p. ")+s.page);
        if(s.blocked) title.unshift(tr("已失效，请勿引用","Flagged, do not cite"));
        source.dataset.blocked=String(!!s.blocked);
        source.append(el("summary",title.filter(Boolean).join(" · ")),note("SHA-256 "+s.digest));
        if(s.text) source.append(el("pre",s.text));
        sources.append(source);
      }
      item.append(sources);
      if(paper.history.length) {
        const history=el("details");
        history.append(el("summary",tr("人工决定记录 ","Decision history ")+paper.history.length));
        for(const event of paper.history) history.append(el("p",[event.created,labels[event.decision],event.reason].join(" · ")));
        item.append(history);
      }
      return item;
    }
    function replay(priority) {
      const box=el("details","","lab-panel");
      box.classList.add("screen-replay");
      const total=priority.included+priority.excluded;
      box.append(el("summary",tr("离线回放 · 比较前 50 篇的纳入数","Offline replay · inclusions in the first 50")));
      box.append(note(tr(
        `仅用本轮来源有效、已人工纳入（${priority.included}）或排除（${priority.excluded}）的论文。每读一篇才揭示其最终决定。样本少或仅有一类时，结果参考价值有限。`,
        `Uses only valid records with final human decisions (${priority.included} included, ${priority.excluded} excluded). Reveals one decision per step. Small or single-class samples are inconclusive.`)));
      const result=group("lab-stack");
      box.append(result);
      box.ontoggle=()=>{
        if(!box.open||result.childElementCount) return;
        if(total<2) {
          result.append(note(tr("至少需两篇已纳入或排除的论文。","At least two final decisions required.")));
          return;
        }
        const limit=Math.min(50,total);
        const cuts=new Set([Math.floor(limit/2),10,25,limit]);
        for(const {read,baseline,found} of priority.replay()) if(cuts.has(read)) {
          const point=row(el("strong",tr(`读完 ${read} 篇`,`After ${read}`)),
            el("span",tr("原顺序 ","Original ")+baseline),el("span",tr("主动学习 ","Active learning ")+found));
          point.dataset.read=read;
          result.append(point);
        }
      };
      return box;
    }
    function queue(current,editable) {
      const selected=new Set();
      const list=group("lab-stack screen-list");
      const priority=window.OmicFlowScreeningPriority(current.rows);
      const sort=menu("order",tr("待筛顺序","Pending order"),[["original",tr("原顺序","Original order")],
        ["priority",tr("优先看哪些 · 主动学习","Active learning · prioritize pending")]]);
      sort.value=order;
      const help=note(priority.included+priority.excluded?tr(
        "按与已纳入及排除论文的文本相似度重排待筛项。来源失效或有冲突的论文保留原位。低分不会自动排除。",
        "Reorders pending papers by text similarity to included and excluded papers. Flagged papers stay in place. No automatic exclusions."):
        tr("本轮尚无可用的纳入或排除决定，保留原顺序。","Original order until a valid inclusion or exclusion is recorded."));
      let ranked;
      const decision=menu("decision",tr("人工决定","Decision"),[["all",tr("全部决定","All decisions")],...Object.entries(labels)]);
      const suggested=menu("suggestion",tr("筛选建议","Suggestion"),[["all",tr("全部建议","All suggestions")],
        ...["include","exclude","review"].map(key=>[key,tr("建议 ","Suggested ")+labels[key]])]);
      const input=el("input");
      input.type="search"; input.placeholder=tr("查标题或链接","Find title or URL");
      input.setAttribute("aria-label",input.placeholder);
      input.value=search; decision.value=filter; suggested.value=suggestion;
      const reason=el("textarea");
      reason.name="reason"; reason.rows=2; reason.maxLength=1000;
      reason.oninput=()=>{decisionChanged=!!reason.value.trim();sync();};
      const buttons=["include","exclude","review","pending"].map(key=>button(key,
        key==="pending"?tr("恢复待筛","Reset"):labels[key],()=>run({
          action:"decide",ids:[...selected],reason:reason.value.trim(),decision:key
        }),key==="include"));
      const chosen=el("strong");
      const all=button("all","",()=>{
        if(selected.size===visible.length) selected.clear();
        else for(const paper of visible) selected.add(paper.id);
        paint();
      });
      const batch=group("lab-panel lab-stack screen-batch",row(all,chosen),
        field(tr("本批决定理由","Reason for this batch"),reason),row(...buttons));
      batch.hidden=!editable;
      const previous=button("previous",tr("上一页","Previous"),()=>{page--;paint();});
      const next=button("next",tr("下一页","Next"),()=>{page++;paint();});
      const position=note("");
      const pages=row(previous,position,next);
      const size=12;
      let visible=[];
      function sync() {
        chosen.textContent=tr("已选 ","Selected ")+selected.size+" / "+visible.length;
        const checked=selected.size>0;
        all.disabled=!visible.length;
        all.textContent=checked&&selected.size===visible.length?tr("取消全选","Clear selection"):tr("全选筛选结果","Select all matches");
        for(const b of buttons) b.disabled=!checked||!reason.value.trim();
        if(visible.some(p=>selected.has(p.id)&&p.blocked)) buttons[0].disabled=true;
      }
      function paint() {
        const num=Math.ceil(visible.length/size);
        page=Math.min(page,Math.max(0,num-1));
        pages.hidden=num<=1;
        position.textContent=(page+1)+" / "+num;
        previous.disabled=page===0; next.disabled=page>=num-1;
        list.replaceChildren();
        if(!visible.length) list.append(note(tr("没有匹配的文献。","No matching papers.")));
        for(const paper of visible.slice(page*size,(page+1)*size)) {
          const check=el("input");
          check.type="checkbox"; check.dataset.select=paper.id;
          check.checked=selected.has(paper.id); check.disabled=!editable;
          check.onchange=()=>{if(check.checked) selected.add(paper.id);else selected.delete(paper.id);sync();};
          list.append(article(paper,check));
        }
        sync();
      }
      function apply() {
        selected.clear();
        const term=search.trim().toLowerCase();
        help.hidden=order!=="priority";
        const rows=order==="priority"?(ranked??=priority.rank()):current.rows;
        visible=rows.filter(p=>(filter==="all"||filter===p.decision)&&(suggestion==="all"||p.suggestion===suggestion)&&
          (!term||[p.title,...p.urls].some(v=>v.toLowerCase().includes(term))));
        paint();
      }
      input.oninput=()=>{search=input.value;page=0;apply();};
      decision.onchange=()=>{filter=decision.value;page=0;apply();};
      suggested.onchange=()=>{suggestion=suggested.value;page=0;apply();};
      sort.onchange=()=>{order=sort.value;page=0;apply();};
      apply();
      return group("lab-stack",row(input,decision,suggested,sort),help,replay(priority),batch,pages,list);
    }
    function render() {
      const {rounds,current}=data;
      const reload=button("reload",tr("刷新","Refresh"),()=>read());
      const header=row(el("h3",data.title||tr("课题文献","Study papers")),reload);
      panel.replaceChildren(header);
      if(!data.study||(!current&&!data.snapshots.length)) {
        panel.append(note(tr("请在课题中发起联合检索，等待返回文献后再刷新。","Run a joint search in a study and refresh after it returns papers.")));
        return;
      }
      if(!current) {
        panel.append(setup(null));
        return;
      }
      const latest=rounds[0].round===current.round;
      const roundsMenu=menu("round",tr("筛选轮次","Screening round"),rounds.map(r=>[r.round,
        tr("第 ","Round ")+r.round+tr(" 轮","")+" · "+r.created]));
      roundsMenu.value=current.round;
      roundsMenu.onchange=()=>{
        const round=Number(roundsMenu.value);
        roundsMenu.value=current.round;
        read(round);
      };
      header.prepend(roundsMenu);
      const controls=row(button("export",tr("导出筛选清单 CSV","Export screening CSV"),()=>run({action:"export"})));
      if(latest) controls.append(button(current.paused?"resume":"pause",current.paused?tr("继续筛选","Resume"):tr("暂停筛选","Pause"),
        ()=>run({action:"pause",paused:!current.paused})));
      if(window.OmicFlowLab.has("matrix")) controls.append(button("matrix",tr("打开证据表","Evidence table"),
        ()=>window.OmicFlowLab.open("matrix",{study:data.study,round:current.round})));
      panel.append(controls);
      if(!latest) panel.append(note(tr("历史轮次仅供查看。","Past rounds are read-only.")));
      else if(current.paused) panel.append(note(tr("本轮已暂停，恢复后可补筛或修改决定。","Paused. Resume to add snapshots or change decisions.")));
      panel.append(tally(current),note(tr("纳入词 ","Include ")+current.include.split("\n").join(" · ")+
        (current.exclude?tr("　排除词 ","   Exclude ")+current.exclude.split("\n").join(" · "):"")));
      if(latest) panel.append(setup(current));
      else panel.append(note(tr("检索版本 ","Snapshots ")+current.versions.map(v=>"v"+v).join(", ")));
      pinned=null;
      panel.append(queue(current,latest&&!current.paused));
    }
    return read(options?.round,options?.study);
  },
});
