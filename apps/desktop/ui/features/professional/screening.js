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
    let identityOpen=false, identityChanged=false;
    let knownOpen=false, knownChanged=false;
    const ballots=new Map();
    const overwrite=(keep="")=>(!knownChanged&&[...ballots.keys()].every(id=>id===keep)&&(!criteriaChanged||keep==="criteria")&&(!decisionChanged||keep==="decision")&&(!identityChanged||keep==="identity")) ||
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
      const preview=action==="zotero"&&!request.selected;
      const audit=action==="lock_known"||action==="check_known";
      const exporting=action==="export"||action==="export_csl";
      if(!audit&&!exporting&&!preview&&!overwrite(["create","extend"].includes(action)?"criteria":action==="decide"?"decision":request.ballot?.id||action)) return;
      if(action!=="read") {
        Object.assign(request,{study:data.study,revision:data.revision});
        if(action!=="create"&&action!=="lock_known") request.round=data.current?.round;
      }
      busy=panel.inert=true;
      report(tr("正在读取本地档案…","Reading local records…"));
      try {
        const result=await invoke("study_screening",{projectPath,sessionId,request});
        if(!active()) return;
        if(expectedStudy!=null&&result.study!==expectedStudy)
          throw Error(tr("课题已切换，请重新读取当前课题。","Study changed. Reload the current study."));
        if(exporting) {report(tr("已导出 ","Exported ")+result.path);return;}
        if(preview) {report("");return result.preview;}
        if(audit) {report("");return result;}
        if(data?.current?.round!==result.current?.round||data?.study!==result.study) {
          filter=suggestion="all"; search=""; order="original"; page=0;
        } else if(order==="priority"&&action==="decide") page=0;
        knownChanged=criteriaChanged=decisionChanged=identityChanged=false;
        ballots.clear();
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
    function knownAudit(){
      const box=el("details","","lab-panel");
      box.open=knownOpen;
      box.ontoggle=()=>{if(box.isConnected)knownOpen=box.open;};
      const input=Object.assign(el("textarea"),{name:"known-papers",rows:3,maxLength:32768,placeholder:"10.1234/example\nPMID: 123456"});
      input.oninput=()=>{knownChanged=!!input.value.trim();};
      const history=group("lab-stack");
      const lock=button("lock-known",tr("新增并锁定清单","Lock a new list"),async()=>{
        const reply=await run({action:"lock_known",entries:input.value,after:data.known?.[0]?.id||0});
        if(!reply)return;
        data.known=reply.known;
        input.value="";knownChanged=false;
        show();
        report(tr("清单已锁定。完成新检索后刷新。","List locked. Refresh after a new search."));
      });
      box.append(el("summary",tr("已知论文召回核验","Known-paper coverage")),
        note(tr("检索前锁定，不发送给模型。只在本机核验本会话的新检索。清单不能编辑，修订时另建一份。",
          "Lock before searching. Lists stay local and outside model prompts. Only new searches in this session qualify. Create another list for changes.")),
        field(tr("每行一个 DOI 或 PMID，每篇只填一个","One DOI or PMID per line and per paper"),input),row(lock),history);
      const states={
        not_found:tr("快照未检出","Absent from snapshot"),unknown:tr("快照有缺失标识，无法核验","Missing identifiers in snapshot"),
        alias:tr("同一记录匹配多个已知标识，待核","Multiple registered identifiers on one record"),
        unscreened:tr("本轮未筛此快照","Snapshot outside this round"),pending:labels.pending,review:labels.review,
        excluded:labels.exclude,blocked:tr("来源失效或标识冲突","Blocked or conflicting evidence"),
        uncited:tr("已纳入，正文没有可核实引用","Included, no verified citation"),
        no_manuscript:tr("已纳入，尚无新稿","Included, no new manuscript"),cited:tr("已在正文引用","Cited in manuscript")
      };
      function show(){
        if(!data.known?.length)return;
        const list=menu("known-list",tr("已锁定清单","Locked lists"),data.known.map(v=>[v.id,
          "#"+v.id+" · "+(v.invalid?tr("清单不可用","Invalid list"):v.count+" · "+v.created)]));
        const selector=group("lab-stack"),output=group("lab-stack");
        const update=()=>{
          output.replaceChildren();
          const selected=data.known[list.selectedIndex];
          if(selected.invalid){selector.replaceChildren(note(tr("清单摘要异常，无法核验。","List integrity check failed.")));return;}
          const choices=new Map(data.snapshots.map(s=>[s.version,"v"+s.version+" · "+s.question]));
          for(const v of data.current?.versions||[])if(!choices.has(v))choices.set(v,"v"+v);
          const versions=[...choices].filter(([v])=>v>selected.cutoff);
          if(!versions.length){
            selector.replaceChildren(note(tr("待新检索归档后刷新。","Refresh after a new search is archived.")));return;
          }
          const version=menu("known-version",tr("锁定后的检索快照","Post-lock snapshot"),versions);
          version.onchange=()=>output.replaceChildren();
          const check=button("check-known",tr("核验当前快照和轮次","Check snapshot and round"),async()=>{
            output.replaceChildren();
            const r=await run({action:"check_known",id:selected.id,version:Number(version.value)});
            if(!r)return;
            const count=n=>n==null?tr("不可核验","Unavailable"):n+"/"+r.total;
            output.append(el("strong",tr("检出 ","Found ")+count(r.found)+tr(" · 纳入 "," · Included ")+count(r.included)+tr(" · 正文引用 "," · Cited ")+count(r.cited)),
              note("v"+r.version+tr(" · 筛选轮次 "," · Round ")+(r.round??"—")+tr(" · 稿件版本 "," · Manuscript ")+(r.manuscript??"—")),
              note(tr("仅统计已知集合。缺少来源、未筛选和合理排除需分别判断。仅计已纳入且有可核实正文引用的论文。",
                "Known set only. Review missing evidence, unscreened items and valid exclusions separately. Citations count only verified references to included papers.")));
            if(r.unresolved)output.append(note(tr("未能核定的标识数 ","Unresolved identifiers ")+r.unresolved+tr("，上方仅列已确认数。",". Counts above show confirmed matches only.")));
            for(const item of r.rows)output.append(el("p",item.identifier+(item.locators?" ["+item.locators.join(", ")+"]":"")+" · "+
              states[item.first]+(item.reason?" · "+item.reason:"")));
          });
          selector.replaceChildren(version,row(check));
        };
        list.onchange=update;
        history.replaceChildren(list,selector,output);update();
      }
      show();return box;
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
      const independent=Object.assign(el("input"),{type:"checkbox",name:"independent",checked:!!current?.independent});
      independent.onchange=refresh;
      const additions=()=>[...selected].filter(id=>!current?.versions.includes(id));
      const extend=button("extend",tr("补入新快照","Add snapshots"),()=>run({action:"extend",versions:additions()}));
      const create=button("create",current?tr("锁定新一轮","Start new round"):tr("锁定并开始筛选","Lock and screen"),()=>run({
        action:"create",versions:[...selected],include:include.value.trim(),exclude:exclude.value.trim(),independent:independent.checked
      }),true);
      const count=note("");
      function refresh() {
        criteriaChanged=independent.checked!==!!current?.independent||include.value!==(current?.include||"")||exclude.value!==(current?.exclude||"")||
          initial.size!==selected.size||[...initial].some(id=>!selected.has(id));
        count.textContent=tr("已选 ","Selected ")+selected.size+" / 100";
        create.disabled=!include.value.trim()||!selected.size||selected.size>100;
        extend.disabled=independent.checked||current?.independent||current?.paused||!additions().length||selected.size>100||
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
        field(tr("新轮次启用独立双筛及第三人裁决","Use independent screening and adjudication in the new round"),independent),
        note(tr("双筛轮次固定来源。署名仅为本地自报，无法验证审稿人身份。","Dual review locks the sources. Local names are self-reported and unverified.")),
        row(create,count));
      refresh();
      box.append(panel);
      return box;
    }
    function zotero(current,editable) {
      const box=el("details","","lab-panel");
      const mapped=current.rows.filter(p=>p.zotero_key);
      box.append(el("summary",tr("Zotero 引文键 · 已映射 ","Zotero citation keys · mapped ")+mapped.length));
      const content=group("lab-stack",note(tr(
        "仅匹配本轮 DOI 或 PMID。内部引文键不变。导出 CSL JSON 仅包含已映射且来源有效的论文。",
        "Match this round by DOI or PMID. Internal keys stay unchanged. CSL JSON exports valid mapped papers only.")));
      box.append(content);
      if(mapped.length) {
        const list=group("screen-snapshots");
        for(const p of mapped) {
          const item=row(el("strong",p.zotero_key),el("span",p.title));
          if(p.blocked) item.append(el("span",tr("来源失效","Flagged"),"lab-error"));
          if(editable) item.append(button("unlink",tr("解绑","Unlink"),()=>{
            if(window.confirm(tr("确认解绑引文键？","Unlink this citation key?")+" "+p.zotero_key))
              run({action:"unlink",id:p.id,key:p.zotero_key});
          }));
          list.append(item);
        }
        const save=button("export_csl",tr("导出映射 CSL JSON","Export mapped CSL JSON"),()=>run({action:"export_csl"}));
        save.disabled=mapped.every(p=>p.blocked);
        content.append(list,save);
      }
      if(!editable) return box;
      const picker=el("input");
      picker.type="file"; picker.name="zotero"; picker.accept=".json,application/json";
      const review=group("lab-stack");
      content.append(field(tr("预览 CSL JSON 或 Better BibTeX JSON","Preview CSL JSON or Better BibTeX JSON"),picker),
        note(tr("需显式提供 citation-key 或 citationKey。最多 2,000 条，8 MiB。冲突项须先修正文件或解绑后再导入。",
          "Requires citation-key or citationKey. Up to 2,000 items and 8 MiB. Resolve conflicts in the file or unlink first.")),review);
      const reasons={
        available:tr("可绑定","Available"),same:tr("已绑定","Already linked"),
        invalid_key:tr("引文键缺失、格式无效或占用内部命名空间","Missing, invalid or reserved citation key"),
        invalid_id:tr("DOI 或 PMID 缺失或无效","Missing or invalid DOI or PMID"),
        unmatched:tr("本轮无匹配","No match in this round"),blocked:tr("来源失效或冲突","Source flagged"),
        conflict_id:tr("标识互相矛盾","Conflicting identifiers"),
        duplicate_key:tr("文件中引文键重复","Duplicate key in file"),
        duplicate_paper:tr("文件中同一论文有多个键","Multiple keys for the same paper"),
        occupied:tr("此键已绑定其他论文","Key already in use"),linked:tr("此论文已绑定其他键","Paper already linked")
      };
      picker.onchange=async()=>{
        review.replaceChildren();
        const file=picker.files[0];
        if(!file) return;
        picker.disabled=true;
        try {
          if(file.size>8*1024*1024) throw Error();
          const json=JSON.parse(await file.text());
          if(!active()||!picker.isConnected) return;
          const items=Array.isArray(json)?json:json?.items;
          if(!Array.isArray(items)||!items.length||items.length>2000) throw Error();
          // Send only identifiers and keys. Notes, attachments and paths stay out of the request.
          const entries=items.map(item=>{
            if(!item||typeof item!=="object") throw Error();
            const key=item["citation-key"]??item.citationKey??"";
            if(item.citationKey!=null&&item.citationKey!==key) throw Error();
            return {key:key.trim(),doi:(item.DOI??"").trim(),pmid:(item.PMID??"").trim()};
          });
          const preview=await run({action:"zotero",entries});
          if(!preview||!active()||!picker.isConnected) return;
          const papers=new Map(current.rows.map(p=>[p.id,p]));
          const list=group("screen-snapshots"),selected=new Set();
          const save=button("map-keys",tr("确认所选映射","Confirm selected mappings"),
            ()=>run({action:"zotero",entries,selected:[...selected]}),true);
          save.disabled=true;
          let available=0;
          preview.forEach(({id,status},i)=>{
            const paper=papers.get(id),entry=entries[i];
            const check=el("input");
            check.type="checkbox"; check.dataset.match=status; check.disabled=status!=="available";
            if(!check.disabled) available++;
            check.onchange=()=>{
              if(check.checked) selected.add(i); else selected.delete(i);
              save.disabled=!selected.size;
            };
            const label=el("label","","screen-option");
            const details=[i+1,entry.key,entry.doi,entry.pmid&&"PMID "+entry.pmid,paper?.title,paper?.zotero_key,reasons[status]];
            label.append(check,el("span",details.filter(Boolean).join(" · ")));
            list.append(label);
          });
          review.append(note(tr("可绑定 ","Available ")+available+" / "+entries.length),list,save);
        } catch {
          if(active()&&picker.isConnected) report(tr("文件格式或大小不符合要求，请核对 JSON。","Check the JSON file format and size."),true);
        } finally {
          picker.disabled=false;
          picker.value="";
        }
      };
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
    function review(paper,editable) {
      const {state,pin,submitted,votes}=paper.review;
      const seats={first:tr("初筛 A","Reviewer A"),second:tr("初筛 B","Reviewer B"),arbiter:tr("第三人裁决","Adjudicator")};
      const names={waiting:tr("等待两份初筛","Waiting for independent votes"),dispute:tr("待裁决","Needs adjudication"),
        final:tr("已定案","Final"),stale:tr("来源变更，须另建一轮","Source changed, start another round")};
      const panel=group("lab-stack",el("strong",names[state]+" · "+submitted.length));
      panel.dataset.review=state;
      if(submitted.length===1) panel.append(note(seats[submitted[0]]+tr(" 已提交，双方提交前隐藏决定与依据。"," submitted. Votes and reasons stay hidden until both submit.")));
      for(const vote of votes) panel.append(note([seats[vote.seat],vote.reviewer,labels[vote.decision],vote.reason,vote.submitted].join(" · ")));
      if(!editable||!["waiting","dispute"].includes(state)) return panel;
      const available=state==="dispute"?["arbiter"]:["first","second"].filter(k=>!submitted.includes(k));
      const seat=menu("seat",tr("席位","Seat"),available.map(k=>[k,seats[k]]));
      const reviewer=Object.assign(el("input"),{name:"reviewer",maxLength:80});
      const reason=Object.assign(el("textarea"),{name:"reviewReason",maxLength:1000,rows:2});
      const vote=menu("vote",tr("独立决定","Vote"),[["",tr("选择决定","Choose decision")],["include",labels.include],["exclude",labels.exclude]]);
      const save=button("assess",state==="dispute"?tr("提交裁决","Submit ruling"):tr("提交独立初筛","Submit ballot"),()=>{
        if(!window.confirm(tr("本轮每个席位只可提交一次。确认提交？","Each seat may submit once per paper in this round. Submit?"))) return;
        run({action:"assess",ballot:{id:paper.id,pin,seat:seat.value,reviewer:reviewer.value.trim(),reason:reason.value.trim(),decision:vote.value}});
      },true);
      const saved=ballots.get(paper.id);
      if(saved) [seat.value,reviewer.value,reason.value,vote.value]=saved;
      function sync() {
        save.disabled=!(reviewer.value.trim()&&reason.value.trim()&&vote.value);
        if(reviewer.value||reason.value||vote.value) ballots.set(paper.id,[seat.value,reviewer.value,reason.value,vote.value]);
        else ballots.delete(paper.id);
      }
      reviewer.oninput=reason.oninput=vote.onchange=seat.onchange=sync;
      sync();
      panel.append(row(seat,vote),field(tr("本地署名（未验证）","Local name (unverified)"),reviewer),field(tr("决定依据","Rationale"),reason),row(save));
      return panel;
    }
    function article(paper,check,editable) {
      const item=el("article","","lab-stack lab-panel");
      item.dataset.paper=paper.id;
      const heading=el("label","","screen-option");
      heading.append(check,el("strong",paper.title));
      const user=el("span",tr("人工 · ","Decision · ")+labels[paper.decision],"screen-badge");
      user.dataset.decision=paper.decision;
      item.append(heading,row(user,el("span",tr("建议 · ","Suggested · ")+labels[paper.suggestion]),note(paper.reason)));
      if(paper.zotero_key) item.append(note("Zotero · "+paper.zotero_key));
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
      if(paper.review) item.append(review(paper,editable));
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
      if(current.independent) {
        decision.add(new Option(tr("等待初筛","Waiting for ballots"),"waiting"));
        decision.add(new Option(tr("待裁决","Needs adjudication"),"dispute"));
      }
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
      batch.hidden=!editable||current.independent;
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
          check.checked=selected.has(paper.id); check.disabled=!editable||current.independent;
          check.hidden=!!current.independent;
          check.onchange=()=>{if(check.checked) selected.add(paper.id);else selected.delete(paper.id);sync();};
          list.append(article(paper,check,editable));
        }
        sync();
      }
      function apply() {
        selected.clear();
        const term=search.trim().toLowerCase();
        help.hidden=order!=="priority";
        const rows=order==="priority"?(ranked??=priority.rank()):current.rows;
        visible=rows.filter(p=>(filter==="all"||filter===p.decision||filter===p.review?.state)&&(suggestion==="all"||p.suggestion===suggestion)&&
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
    function identities({rows,identity},editable) {
      const {pins,candidates,history}=identity;
      const byId=new Map(rows.map((r,i)=>[r.id,{r,n:i+1}]));
      const labels={same_report:tr("重复条目","Duplicate report"),same_study:tr("同研究的不同报告","Different reports of one study"),
        different:tr("不同研究","Distinct studies"),defer:tr("暂缓","Defer")};
      const box=el("details","","lab-panel");
      box.open=identityOpen;
      box.ontoggle=()=>{if(box.isConnected) identityOpen=box.open;};
      const counts=c=>c.records+tr(" 条 · "," records · ")+c.reports+tr(" 份报告 · "," reports · ")+c.studies+tr(" 项研究"," studies");
      box.append(el("summary",tr("相似文献复核 · ","Compare reports · ")+candidates.length),
        note(tr("有效来源　","Eligible　")+counts(identity.all)),note(tr("已纳入　","Included　")+counts(identity.included)),
        note(tr("相似分仅供排序。归组仅影响以上统计，保留原来源、引文键和纳排决定。","Scores only rank pairs. Grouping affects these counts only. Sources, citation keys and decisions are unchanged.")));
      const num=id=>"#"+(byId.get(id)?.n||id.slice(0,8));
      const past=el("details");
      past.append(el("summary",tr("复核记录 ","History ")+history.length));
      for(const h of history) past.append(note(h.ids.map(num).join(" / ")+" · "+labels[h.relation]+
        (!h.latest?tr("（历史）"," (superseded)"):h.stale?tr("（来源已变，需复核）"," (changed, review again)"):"")+" · "+h.reason));
      if(history.length) box.append(past);
      const available=rows.filter(r=>pins[r.id]).map(r=>[r.id,num(r.id)+" "+r.title.slice(0,65)]);
      if(available.length<2) return box;
      const entries=[...candidates,...history.filter(h=>h.latest&&h.ids.every(id=>pins[id]))];
      const pairs=menu("pairs",tr("候选组合","Pairs"),[["",tr("手动选择两条记录","Select two records")],
        ...entries.map(({ids,score,relation,stale},i)=>[i,ids.map(num).join(" / ")+" · "+
          (stale?tr("来源已变","Changed"):labels[relation]||score+" / 100")])]);
      const left=menu("left",tr("条目一","First record"),available),right=menu("right",tr("条目二","Second record"),available);
      const relation=menu("relation",tr("归组决定","Relationship"),[["",tr("选择归组决定","Choose relationship")],...Object.entries(labels)]);
      const reason=el("textarea");
      reason.name="identityReason"; reason.rows=2; reason.maxLength=1000;
      const ids=()=>[left.value,right.value];
      const save=button("identity",tr("记录复核","Record ruling"),()=>run({action:"identity",pair:{
        ids:ids(),pins:ids().map(id=>pins[id]),relation:relation.value,reason:reason.value.trim()}}),true);
      const compare=group("lab-stack");
      function sync() {
        identityChanged=!!(reason.value||relation.value);
        save.disabled=!editable||left.value===right.value||!relation.value||!reason.value.trim();
      }
      function show() {
        compare.replaceChildren(...ids().map(id=>{
          const {r}=byId.get(id),meta=r.profile||{};
          return group("lab-panel",el("strong",num(id)+" "+r.title),note([meta.author||"—",meta.year||"—",meta.detail,...r.urls].filter(Boolean).join(" · ")),
            ...r.sources.map(s=>note("v"+s.version+" ["+s.locator+"] "+s.database+(s.blocked?tr(" · 已失效"," · blocked"):""))));
        }));
        relation.value=reason.value="";
        sync();
      }
      function choose() {
        if(pairs.value!=="") [left.value,right.value]=entries[Number(pairs.value)].ids;
        show();
      }
      left.onchange=right.onchange=()=>{pairs.value="";show();};
      pairs.onchange=choose;
      reason.oninput=relation.onchange=sync;
      right.selectedIndex=1;
      if(entries.length) pairs.selectedIndex=1;
      choose();
      box.append(group("lab-stack",pairs,left,right,compare));
      if(editable) box.append(group("lab-stack",relation,field(tr("复核依据","Rationale"),reason),row(save)));
      return box;
    }
    function render() {
      const {rounds,current}=data;
      const reload=button("reload",tr("刷新","Refresh"),()=>read());
      const header=row(el("h3",data.title||tr("课题文献","Study papers")),reload);
      panel.replaceChildren(header);
      if(data.study)panel.append(knownAudit());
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
      if(current.independent) panel.append(note(tr("独立双筛 · 待裁决 ","Independent screening · disputes ")+current.rows.filter(r=>r.review?.state==="dispute").length+
        tr("。署名未经验证，初筛不一致时由第三人裁决。"," · Names are unverified. A third reviewer resolves disagreements.")));
      panel.append(tally(current),note(tr("纳入词 ","Include ")+current.include.split("\n").join(" · ")+
        (current.exclude?tr("　排除词 ","   Exclude ")+current.exclude.split("\n").join(" · "):"")));
      if(latest) panel.append(setup(current));
      else panel.append(note(tr("检索版本 ","Snapshots ")+current.versions.map(v=>"v"+v).join(", ")));
      pinned=null;
      if(current.identity) panel.append(identities(current,latest&&!current.paused));
      panel.append(zotero(current,latest&&!current.paused),queue(current,latest&&!current.paused));
    }
    return read(options?.round,options?.study);
  },
});
