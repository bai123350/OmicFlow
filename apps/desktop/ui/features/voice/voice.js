"use strict";

(() => {
  const tr=(zh,en)=>window.KagentLocale.text(zh,en);
  const get=id=>document.getElementById("voice-"+id);
  const invoke=(cmd,args)=>window.KagentNavigation.invoke(cmd,args);
  const chat=window.KagentChat, view=window.KagentStudyView;
  let workspace={}, session=null;
  function current(s){
    return session===s && s && document.body.dataset.view==="workspace" &&
      s.projectPath===history.state?.project?.path && s.sessionId===chat.sessionId;
  }
  function status(text){get("state").textContent=text;}
  function end(error=""){
    const old=session;
    session=null;
    old?.unlisten?.();
    if(old)void invoke("voice_stop",{voiceId:old.id}).catch(()=>{});
    get("panel").hidden=!error;
    get("toggle").setAttribute("aria-pressed","false");
    get("pause").hidden=true;
    get("answer").textContent=get("caption").textContent=get("detail").textContent="";
    status(error);
  }
  function update(next){
    workspace=next;
    get("toggle").hidden=!(next.active && next.projectPath && Number.isSafeInteger(next.sessionId));
    if(session && (!current(session)||session.projectPath!==next.projectPath||session.sessionId!==next.sessionId))end();
  }
  function failure(s,e){if(current(s))status(String(e));}
  async function control(s,operation){
    if(!current(s))return;
    try{await invoke("voice_"+operation,{voiceId:s.id});}catch(e){failure(s,e);}
  }
  async function speak(s,text,detail=""){
    if(!current(s))return;
    get("answer").textContent=text;
    get("detail").textContent=detail;
    const playbackId=s.playback=crypto.randomUUID();
    s.paused=false;
    const parts=Array.from(text);
    const spoken=parts.length>1800 ? parts.slice(0,1760).join("")+tr("。内容较长，余下部分请看屏幕。",". More on screen.") : text;
    await invoke("voice_play",{voiceId:s.id,playbackId,text:spoken});
  }
  function event(s,p){
    if(!current(s)||p?.voice_id!==s.id||p.project_path!==s.projectPath||p.session_id!==s.sessionId||
      !Number.isSafeInteger(p.seq)||p.seq<=s.seq)return;
    s.seq=p.seq;
    const listening=tr("正在听 · 本机识别","Listening locally");
    if(p.kind==="stopped")return end();
    if(p.kind==="error")return end(p.text||tr("语音服务已停止","Voice stopped"));
    if(p.kind==="warning")return status(p.text);
    if(p.kind==="listening")return status(listening);
    if(p.kind==="partial"){get("caption").textContent=p.text;return;}
    if(["speaking","paused","ended"].includes(p.kind)){
      if(!s.playback||p.playback_id!==s.playback)return;
      s.paused=p.kind==="paused";
      const done=p.kind==="ended";
      if(done)s.playback=null;
      status(done?listening:s.paused?tr("已暂停 · 正在听","Paused · Listening"):tr("正在讲 · 说“停一下”可打断","Speaking · Say “pause”"));
      get("pause").hidden=done;
      get("pause").textContent=s.paused?tr("继续播报","Resume"):tr("暂停播报","Pause");
      return;
    }
    if(p.kind!=="final"||!p.utterance_id||s.seen.has(p.utterance_id)||!p.text?.trim())return;
    s.seen.add(p.utterance_id);
    if(s.seen.size>128)s.seen.delete(s.seen.values().next().value);
    get("caption").textContent=p.text;
    s.local=s.local.then(()=>current(s)&&route(s,p)).catch(e=>failure(s,e));
  }
  async function start(){
    if(session)return end();
    if(get("toggle").hidden)return;
    const s=session={id:crypto.randomUUID(),projectPath:workspace.projectPath,sessionId:workspace.sessionId,
      seq:0,seen:new Set(),pending:[],local:Promise.resolve(),papers:[],focus:null};
    get("panel").hidden=false;
    get("toggle").setAttribute("aria-pressed","true");
    status(tr("正在启动本机语音…","Starting local speech…"));
    try{
      const off=await window.__TAURI__.event.listen("voice-state",e=>event(s,e.payload));
      if(!current(s)){off?.();return;}
      s.unlisten=off;
      await invoke("voice_start",{projectPath:s.projectPath,sessionId:s.sessionId,voiceId:s.id,
        language:window.KagentLocale.language==="en"?"en-US":"zh-CN"});
    }catch(e){if(current(s))end(String(e));}
  }
  // Only an explicit, final utterance reaches the shared chat submission path.
  // Read-only questions can continue while another Agent operation is running.
  async function drain(s){
    if(s.sending)return;
    s.sending=true;
    try{
      while(current(s)&&s.pending.length){
        const item=s.pending[0];
        if(Date.now()-item.time>110000){s.pending.shift();status(tr("上一句话已过期，未执行。","Utterance expired."));continue;}
        if(!chat.readyForVoice){await new Promise(resolve=>setTimeout(resolve,150));continue;}
        s.pending.shift();
        const {p,binding}=item;
        status(tr("正在处理…","Working…"));
        const turn=await chat.sendSpoken(p.text,s.id,p.utterance_id,binding);
        if(!current(s))return;
        if(!turn){status(tr("请求未完成，请查看对话。","Request failed. See chat."));continue;}
        s.discussion=turn.mode==="voice_discussion";
        if(turn.mode==="study_discovery"){
          s.last=null;s.papers=[];s.focus=s.ordered=null;
          await speak(s,turn.answer+tr(" 可以说“看数据”或“有什么变化”。"," Say “datasets” or “what changed”."));
        }else if(s.discussion)await speak(s,turn.answer);
        else if(turn.research_tool?.pubmed_read){
          const source=turn.research_tool.source_evidence?.sources?.[0];
          if(source?.text && s.focus && s.focus.origin===binding.readFrom && s.focus.id===binding.spokenSource &&
             source.level==="abstract" && s.focus.title===source.title)
            Object.assign(s.focus,{text:source.text,level:tr("摘要","Abstract"),truncated:!!source.truncated});
          if(source?.text)await speak(s,(source.truncated?tr("摘要节选。","Excerpt. "):tr("摘要。","Abstract. "))+source.text,source.title);
          else await speak(s,tr("原记录没有可读摘要。","No readable abstract."));
        }else{
          const refs=turn.desk_literature?.sources;
          const resultStatus=turn.research_tool?.status;
          s.last={kind:"literature",origin:turn.request_id,session:s.sessionId,data:{sources:[],status:resultStatus}};
          s.papers=[];
          s.ordered=null;
          s.focus=null;
          if(refs?.length && turn.desk_literature.project===s.projectPath){
            s.last.data={sources:refs,status:resultStatus,evidence:turn.research_tool?.source_evidence,assessment:turn.claim_assessment};
            s.papers=view.sources(s.last);
            await listPapers(s);
          }else await speak(s,resultStatus==="no_results"?view.brief(s.last):tr("本次没有取得能定位的来源，请查看检索回执。","No locatable sources returned. See the receipt."));
        }
      }
    }finally{s.sending=false;}
  }
  function submit(s,p,binding={}){
    if(s.pending.length>=8)return status(tr("语音队列已满，本句未发送。","Queue full. Utterance skipped."));
    s.pending.push({p,binding,time:Date.now()});
    void drain(s).catch(e=>failure(s,e));
  }
  const digits=["零","一","二","三","四","五","六","七","八","九","十"];
  function number(t){
    const n=t.match(/(?:第|来源|\[)\s*([零一二三四五六七八九十]+|\d+)/u)?.[1];
    if(!n)return ["first","second","third","fourth","fifth"].findIndex(x=>t.includes(x))+1;
    if(/^\d+$/u.test(n))return Number(n);
    if(digits.includes(n))return digits.indexOf(n);
    const pair=n.split("十");
    if(pair.length!==2||pair.some(x=>x.length>1 || (x && !digits.includes(x))))return 0;
    return (pair[0]?digits.indexOf(pair[0]):1)*10+(pair[1]?digits.indexOf(pair[1]):0);
  }
  function listPapers(s){
    if(!s.papers.length)return speak(s,tr("没有可以定位的文献。","No archived papers."));
    s.ordered=s.papers.slice(0,5);
    const titles=s.ordered.map((x,i)=>tr("第"+(i+1)+"篇，","Paper "+(i+1)+". ")+Array.from(x.title).slice(0,300).join(""));
    return speak(s,tr("已找到 "+s.papers.length+" 项来源。",s.papers.length+" sources. ")+titles.join("。"));
  }
  function inOrder(s,ids){
    return [...new Set(ids)].map(id=>{
      const matches=s.papers.filter(x=>x.id===id);
      return matches.length===1?matches[0]:null;
    });
  }
  async function lookup(s,kind,exact){
    let before=null,prior;
    for(;;){
      const data=await window.KagentStudies.fetch({projectPath:s.projectPath,sessionId:s.sessionId},{before});
      if(!current(s))return;
      if(prior && (prior.active!==data.active || prior.revision!==data.revision))throw Error(tr("课题已更新，请重试。","Study changed. Try again."));
      if(s.study!=null && s.study!==data.active)throw Error(tr("课题已变更，请重新开启语音。","Study changed. Restart voice."));
      s.study=data.active;
      const v=data.versions.find(x=>exact?x.origin===exact.origin&&x.session===exact.session&&x.kind===exact.kind:
        kind==="papers"?["literature","discovery"].includes(x.kind):
        kind?x.kind===kind:!["validation","briefing"].includes(x.kind));
      if(v||!data.more||!data.versions.length)return v;
      const next=data.versions.at(-1).id;
      if(before!==null&&next>=before)return;
      before=next;prior=data;
    }
  }
  function focus(s,ref){
    s.focus=ref;
    if(!ref.discovery&&ref.session===s.sessionId){
      const turn=workspace.turns?.find(t=>t.request_id===ref.origin && t.desk_literature?.project===s.projectPath);
      if(turn&&chat.focusTurn(ref.origin,s) && !window.KagentResearchSidebar.showCitation(turn,ref.id,{returnFocus:get("toggle")})){
        window.KagentAnswerView.focusSource(turn,ref.id);
      }
    }
    return "["+ref.id+"] "+ref.title+" · "+ref.level+(ref.truncated?tr("（有截断）"," (truncated)"):"")+
      "\n"+(ref.text||tr("未留存原文","No saved passage"))+"\n"+ref.urls.join("\n");
  }
  async function route(s,p){
    const t=p.text.trim().toLowerCase().replace(/[。.!！?？]+$/u,"");
    if(/^(结束语音|关闭语音|结束对话|stop listening)$/u.test(t))return end();
    if(/^(停|停一下|别念了|暂停播报|pause|stop speaking)$/u.test(t))return control(s,"pause");
    if(/^(继续|继续讲|接着说|继续播报|resume|continue speaking)$/u.test(t))return control(s,"resume");
    if(/^(停止检索|停止这次检索|stop search)$/u.test(t)){
      const stop=document.getElementById("chat-stop");
      if(!stop.hidden&&stop.getAttribute("aria-disabled")!=="true"){stop.click();status(tr("等待停止回执…","Waiting for the stop receipt…"));}
      else status(tr("没有可停止的检索。","No stoppable search."));
      return;
    }
    if(/^(继续检索|接着查|继续查|继续搜索|continue search|keep searching)$/u.test(t)){
      const turn=workspace.turns?.at(-1);
      if(turn?.research_tool?.can_continue&&turn.research_tool.continuation_project===s.projectPath)
        return submit(s,p,{continueFrom:turn.request_id});
      return speak(s,tr("没有可继续的检索位置。","No live continuation available."));
    }
    if(t==="运行已锁定的两组比较"){
      const v=await lookup(s,"discovery");
      if(!current(s))return;
      const candidates=(v?.data?.datasets||[]).filter(x=>x.eligibility==="exploratory"&&x.databases?.includes("local"));
      if(!s.study||v?.data?.validation_warning||candidates.length!==1)
        return speak(s,tr("没有唯一、有效且通过检查的本地输入，未发起计算。","No unique, eligible local input. No analysis started."));
      const x=candidates[0];
      const result=await window.KagentExperiments.startComparison({projectPath:s.projectPath,sessionId:s.sessionId},
        x.matrix_sha256,x.samples_sha256,s.study,p.utterance_id,s.id);
      if(!current(s))return;
      s.last=null;s.papers=[];s.focus=s.ordered=null;s.discussion=false;
      return speak(s,tr("已登记两组比较。说“看分析结果”可查询回执。","Comparison registered. Say “analysis results” for the receipt."),result.run_id);
    }
    const followup=/^(看数据|数据检查|有哪些数据|看检索记录|联合检索结果|datasets|discovery)$/u.test(t)?"discovery":
      /^(验证计划|看验证计划|下一步怎么验证|validation plan)$/u.test(t)?"validation":
      /^(观测结果|看观测结果|实际结果|observations)$/u.test(t)?"observation":
      /^(有什么变化|最新变化|变化简报|what changed)$/u.test(t)?"briefing":null;
    if(followup){
      const v=await lookup(s,followup);
      if(!current(s))return;
      s.last=v;s.papers=[];s.focus=s.ordered=null;s.discussion=false;
      if(!v)return speak(s,tr("当前课题尚无对应回执。","No matching receipt in this study."));
      if(v.kind==="discovery"&&!v.data.validation_warning&&!v.data.damaged&&!v.data.hidden)s.papers=view.sources(v);
      const detail=v.data.validation_warning?"":[...(v.data.changes||[]),...(v.data.predictions||[]),
        ...(v.data.gaps||[]),...(v.data.datasets||[]).map(x=>x.title+" · "+x.eligibility)].join("\n");
      return speak(s,view.brief(v),"v"+v.id+" · "+v.digest+"\n"+detail);
    }
    const review=/^(?:请|帮我)?(?:讲|说|读|汇报|介绍|看|查看|回顾)?(?:一下|讲|说)?(?:课题)?(?:简报|结论|研究进展|分析结果|实验结果|协作记录|研究假设)$|^(briefing|summary|results|analysis results)$/u.test(t);
    const proof=/^(依据呢|有什么依据|依据是什么|为什么|证据呢|反证呢|最强反例|有什么反证|evidence|why|counterevidence)$/u.test(t);
    const list=/^(读文献列表|列出文献|有哪些文献|list papers)$/u.test(t);
    const paper=/^(?:请|帮我)?(?:打开|看|查看|读|读一下|阅读|朗读)?(?:刚才的?)?(?:(?:这篇|第\s*[一二三四五六七八九十\d]+\s*(?:篇|条)|来源\s*\d+)(?:论文|文献)?(?:的?(?:摘要|原文))?|摘要|原文)$|^open the (first|second|third|fourth|fifth) paper$|^read the abstract$/u.test(t);
    if(!review&&!proof&&!list&&!paper)return submit(s,p);
    if(proof&&s.discussion)return speak(s,tr("刚才是未核验的讨论，没有绑定文献或运行回执。","The discussion has no verified evidence."));
    if((proof||paper)&&s.last?.origin){
      const saved=await lookup(s,null,s.last);
      if(!current(s))return;
      if(!saved||saved.data.validation_warning||saved.data.damaged||saved.data.hidden||
         (s.last.digest && saved.digest!==s.last.digest)){
        s.last=null;s.papers=[];s.focus=s.ordered=null;
        return speak(s,saved?.data?.validation_warning||tr("原版本已更新或无法核实。请重新听简报。","Evidence changed or unavailable. Ask for a new briefing."));
      }
      s.last=saved;
    }
    if(review||proof||list||(!s.papers.length&&!s.last)){
      const kind=/分析|实验|results/u.test(t)?"analysis":/协作/u.test(t)?"workflow":/假设/u.test(t)?"hypothesis":list||paper?"papers":null;
      const v=proof&&s.last?s.last:await lookup(s,kind);
      if(!current(s))return;
      if(!v)return speak(s,view.brief());
      if(v.data.validation_warning||v.data.damaged||v.data.hidden){
        s.last=v;s.papers=[];s.focus=s.ordered=null;
        return speak(s,view.brief(v));
      }
      s.discussion=false;
      s.last=v;
      s.papers=["literature","discovery"].includes(v.kind)?view.sources(v):[];
      s.focus=null;
      if(!proof)s.ordered=null;
      const checked=view.claims(v);
      const shown=(!v.data.status||v.data.status==="succeeded")&&checked.find(c=>!c.gaps.length);
      const onScore=()=>{
        if(v.session===s.sessionId)window.KagentHypothesisResult.disclose(s,[v.origin],get("answer"));
      };
      if(review){
        if(shown)s.ordered=inOrder(s,Array.from(shown.text.matchAll(/\[(\d+)\]/gu),m=>Number(m[1])));
        return speak(s,view.brief(v,onScore),view.title(v)+" · v"+v.id+" · "+v.digest);
      }
      if(proof){
        if(v.kind!=="literature"||(v.data.status&&v.data.status!=="succeeded"))
          return speak(s,view.brief(v,onScore),JSON.stringify(v.data,null,2));
        const counter=/反证|反例|counter/u.test(t);
        const target=shown||checked.find(c=>c.quotes.some(q=>q.relation==="contradicts"));
        const quotes=counter?target?.quotes.filter(q=>q.relation==="contradicts")||[]:shown?.quotes||[];
        if(quotes.length)s.ordered=inOrder(s,quotes.slice(0,2).map(q=>q.source_id));
        const lines=quotes.map(q=>(q.relation==="contradicts"?tr("相反证据","Counterevidence"):tr("引文","Quotation"))+" ["+q.source_id+"] "+q.quote);
        const intro=counter&&target?tr("存在争议的判断。","Disputed interpretation. ")+target.text+" ":"";
        if(lines.length)return speak(s,intro+lines.slice(0,2).join("。"),intro+lines.join("\n"));
        if(counter)return speak(s,tr("这句没有留存匹配的反证原句。","No matching counterevidence saved for this statement."));
        return speak(s,tr("刚才的简报没有能完整定位的支持原句。可说“列出文献”查看已保存的来源。","No traceable supporting quotation for this brief. Say “list papers” for saved sources."));
      }
    }
    if(list)return listPapers(s);
    const n=number(t);
    const ref=/来源/u.test(t)?inOrder(s,[n])[0]:n?(s.ordered||s.papers)[n-1]:s.focus;
    if(!ref)return speak(s,tr("没有唯一对应的文献。请说“打开第二篇”等。","No unique source. Say the paper number."));
    const detail=focus(s,ref);
    if(/摘要|abstract/u.test(t)){
      if(ref.text && ref.level===tr("摘要","Abstract"))return speak(s,(ref.truncated?tr("摘要节选。","Abstract excerpt. "):tr("摘要。","Abstract. "))+ref.text,detail);
      if(ref.discovery)return speak(s,tr("这条候选题录没有可核对的摘要。","This candidate has no verifiable saved abstract."),detail);
      if(ref.session===s.sessionId)return submit(s,p,{readFrom:ref.origin,spokenSource:ref.id});
      return speak(s,tr("旧会话未留存这篇摘要。","No abstract was retained in that chat."),detail);
    }
    return speak(s,ref.title,detail);
  }
  get("toggle").onclick=start;
  get("close").onclick=()=>end();
  get("pause").onclick=()=>session&&control(session,session.paused?"resume":"pause");
  for(const name of ["kagent:chat-session-changed","kagent:project-opened","kagent:workspace-left","kagent:study-changed"]){
    document.addEventListener(name,()=>end());
  }
  document.getElementById("chat-do-clear").addEventListener("click",()=>end());
  window.addEventListener("kagent:localechange",()=>end());
  document.addEventListener("visibilitychange",()=>{if(document.hidden)end();});
  window.addEventListener("pagehide",()=>end());
  window.KagentVoice={update};
})();
