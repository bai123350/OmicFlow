module.exports = async function voiceDialogue() {
  const get = id => document.getElementById(id);
  const check = (ok,message) => { if (!ok) throw Error(message); };
  const tick = () => new Promise(resolve => setTimeout(resolve,20));
  const until = async (condition,message) => {
    for (let n=0;n<120;n++) {
      if (condition()) return;
      await tick();
    }
    throw Error(message + " · " + get("voice-panel").textContent);
  };
  const project = {name:"归档研究",path:"C:\\Research\\VoiceA"};
  const other = {name:"另一研究",path:"C:\\Research\\VoiceB"};
  const first = {id:7,title:"First report",level:"abstract",text:"First retained sentence."};
  const second = {id:12,title:"Second report",level:"abstract",text:"Second retained sentence."};
  const papers = [{id:1,title:"Uncited",level:"bibliography"},second,first];
  const claim = "归档中的两项观察 [7][12]。";
  const archive = {active:1,revision:22,more:false,studies:[{id:1,title:"已保存课题"}],versions:[{
    id:22,session:88,kind:"literature",origin:"3e462c31-61fa-4723-82b1-ea15d8100301",
    created:"2026-02-12T01:02:03Z",digest:"b".repeat(64),data:{
      question:"旧对话中的问题",
      sources:papers.map(({id,title,level}) => ({id,title,level,urls:["https://doi.org/10.1234/report-"+id]})),
      evidence:{project:project.path,sources:papers,claims:[{text:claim,missing_source_ids:[],
        evidence:[first,second].map(p => ({source_id:p.id,relation:"supports",quote:p.text}))},
        {text:"另一个有争议的解释 [7]。",missing_source_ids:[],
          evidence:[{source_id:7,relation:"contradicts",quote:first.text}]}]},
      assessment:{uncovered:false,unreviewed_ids:[],claims:[{
        missing_source_ids:[],supporting_source_ids:[7,12],contrary_source_ids:[],truncated_source_ids:[],matched_entries:[0,1]
      },{missing_source_ids:[],supporting_source_ids:[],contrary_source_ids:[7],truncated_source_ids:[],matched_entries:[0]}]}
    }
  }]};

  let receive, start, seq = 0, holdPlayback = true;
  const plays = [], reads = [], stops = [], controls = [];
  const {event,core} = window.__TAURI__;
  const listen = event.listen, invoke = core.invoke;
  event.listen = async (name,handler) => {
    if (name !== "voice-state") return listen(name,handler);
    // Keep the callback to simulate an already queued message after teardown.
    receive = handler;
    return () => {};
  };
  function emit(kind,text="",extra={}) {
    receive({payload:{voice_id:start.voiceId,project_path:start.projectPath,session_id:start.sessionId,
      seq:++seq,kind,text,playback_id:null,utterance_id:kind==="final"?crypto.randomUUID():null,...extra}});
  }
  core.invoke = async (name,args) => {
    if (name === "voice_start") {start = args;return;}
    if (name === "voice_stop") {stops.push(args);return;}
    if (name === "voice_play") {
      plays.push(args);
      setTimeout(() => {
        emit("speaking","",{playback_id:args.playbackId});
        if (!holdPlayback) emit("ended","",{playback_id:args.playbackId});
      },0);
      return;
    }
    if (name === "voice_pause" || name === "voice_resume") {
      controls.push({name,...args});
      emit(name === "voice_pause" ? "paused" : "speaking","",{playback_id:plays.at(-1).playbackId});
      return;
    }
    if (name === "study_archive") {
      reads.push(args);
      return structuredClone(archive);
    }
    return invoke(name,args);
  };

  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace(project);
    await until(() => window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled &&
      get("voice-toggle").checkVisibility(),"open a voice-capable conversation");
    const input = get("chat-question");
    const draft = "private keyboard-only draft";
    input.value = draft;
    input.dispatchEvent(new Event("input",{bubbles:true}));
    window.KagentChat.attachAssistant({kind:"workflow",id:"draft-only",title:"Draft workflow"});
    get("voice-toggle").click();
    await until(() => start && receive,"start local speech and subscribe");
    check(start.voiceId && start.projectPath === project.path && start.sessionId === 1 && start.language === "zh-CN",
      "bind voice to the current project and session");
    emit("listening");
    emit("partial","检索文献 未结束");
    await until(() => !get("voice-panel").hidden && get("voice-caption").textContent.includes("未结束"),
      "show partial text separately");
    emit("final","错误项目",{project_path:other.path});
    emit("final","过期会话",{voice_id:crypto.randomUUID()});
    emit("final","过期字幕",{seq:1});
    await tick();
    check(!window.chatRequests.length && !plays.length && input.value === draft,
      "partial and out-of-scope inputs have no effect");
    emit("final","讲结论");
    await until(() => plays.some(p => p.text.includes("归档中的两项观察")),"read a grounded brief");
    check(reads.some(r => r.projectPath === project.path && r.sessionId === 1 && !r.action),
      "use a read-only study archive for the current project");
    await until(() => !get("voice-pause").hidden,"wait for playback");
    emit("final","停一下");
    await until(() => controls.at(-1)?.name === "voice_pause","interrupt speech");
    emit("final","接着说");
    await until(() => controls.at(-1)?.name === "voice_resume","resume the same playback");
    check(controls.every(c => c.voiceId === start.voiceId) && !window.stopRequests.length && !stops.length,
      "speech controls cannot cancel a research request or end the conversation");
    holdPlayback = false;
    emit("ended","",{playback_id:plays.at(-1).playbackId});
    emit("final","反证呢");
    await until(() => plays.at(-1).text.includes("这句没有留存匹配的反证原句"),"never borrow a different claim's contrary evidence");
    emit("final","打开第二篇");
    await until(() => get("voice-detail").textContent.includes(second.title),"resolve the second spoken source to number 12");
    await tick();
    const before = plays.length;
    emit("final","读摘要");
    await until(() => plays.slice(before).some(p => p.text.includes(second.text)),"read the retained abstract");
    check(get("voice-detail").textContent.includes(second.text) && !plays.slice(before).some(p => p.text.includes(first.text)) &&
      plays.every(p => p.voiceId === start.voiceId && p.playbackId && !p.text.includes(draft)) &&
      !window.chatRequests.length,"previous conversation is read locally without requesting new research");

    await tick();
    const utterance_id = crypto.randomUUID(), question = "检索文献 睡眠";
    emit("final",question,{utterance_id});
    await until(() => window.chatRequests.length,"submit a research turn from final speech");
    const request = window.chatRequests[0];
    check(request.voiceId === start.voiceId && request.requestId === utterance_id &&
      request.projectPath === project.path && request.sessionId === 1 && request.question === question &&
      !request.workflowId && !request.acpId && !request.specialistId && input.value === draft,
      "send the utterance once without draft attachments or unsubmitted text");
    const pending = plays.length;
    emit("final","依据呢");
    await until(() => plays.slice(pending).some(p => p.text.includes(first.text) && p.text.includes(second.text)),
      "the two archived quotations remain available while a new search is in flight");
    request.complete({request_id:utterance_id,mode:"local",action:"research",user:question,
      answer:"检索已结束。",source_urls:[],evidence:[]});
    await until(() => window.KagentChat.readyForVoice,"finish the first voice request before redelivery");
    emit("final",question,{utterance_id});
    await tick();
    check(window.chatRequests.length === 1 && input.value === draft &&
      window.KagentChat.draftContext().assistant,"a repeated final cannot submit again even after completion");
    emit("final","讲结论");
    await until(()=>plays.at(-1).text.includes(claim),"read the same interpretation again");
    archive.versions[0].data.validation_warning="收到撤回报告，暂停引用。";
    emit("final","依据呢");
    await until(()=>plays.at(-1).text.includes("暂停引用"),"refresh source validity before repeating a quote");
    archive.versions.unshift({id:25,session:1,origin:"changes",kind:"briefing",digest:"c".repeat(64),
      data:{summary:"已暂停旧判断",changes:["v22 暂停引用"]}});
    emit("final","有什么变化");
    await until(()=>plays.at(-1).text.includes("已暂停旧判断"),"read a new briefing");
    const comparisons=[];
    window.KagentExperiments.startComparison=async (...args)=>{comparisons.push(args);return {run_id:args[4]};};
    emit("final","运行已锁定的两组比较");
    await until(()=>plays.at(-1).text.includes("未发起计算"),"missing eligible pair cannot launch");
    check(!comparisons.length,"missing data must remain read only");
    archive.versions.unshift({id:26,session:1,origin:"discovery",kind:"discovery",digest:"d".repeat(64),
      data:{summary:"有一份可探索数据",datasets:[{databases:["local"],eligibility:"exploratory",matrix_sha256:"a".repeat(64),samples_sha256:"b".repeat(64)}]}});
    archive.versions[0].data.papers=[
      {title:"联合检索第一篇",level:"bibliography",sources:[{abstract:{text:"冲突的旧片段"}}]},
      {title:"联合检索第二篇",level:"abstract",sources:[{abstract:{text:"联合检索的摘要片段",truncated:true}}]}
    ];
    emit("final","看数据");
    await until(()=>plays.at(-1).text.includes("有一份可探索数据"),"review the joint search");
    emit("final","打开第二篇");
    await until(()=>plays.at(-1).text.includes("联合检索第二篇"),"resolve the spoken candidate in this discovery");
    emit("final","读摘要");
    await until(()=>plays.at(-1).text.includes("摘要节选。联合检索的摘要片段"),"keep the truncation marker");
    emit("final","列出文献");
    await until(()=>plays.at(-1).text.includes("联合检索第一篇"),"list candidates from the latest search");
    emit("final","读第一篇摘要");
    await until(()=>plays.at(-1).text.includes("没有可核对的摘要"),"never read a rejected excerpt or fetch the wrong turn");
    const runId=crypto.randomUUID();
    emit("final","运行已锁定的两组比较",{utterance_id:runId});
    emit("final","运行已锁定的两组比较",{utterance_id:runId});
    await until(()=>plays.at(-1).text.includes("已登记两组比较"),"start one scoped comparison");
    check(comparisons.length===1 && comparisons[0][3]===1 && comparisons[0][4]===runId && comparisons[0][5]===start.voiceId,
      "the original speech token, study and request bind the run");
    window.KagentNavigation.openWorkspace(other);
    await until(() => stops.some(s => s.voiceId === start.voiceId) && get("voice-panel").hidden,
      "switching projects stops local speech");
    const sent = plays.length;
    emit("final","讲结论");
    await tick();
    check(window.chatRequests.length === 1 && plays.length === sent && !get("voice-detail").textContent,
      "late voice messages cannot re-open the previous project's evidence");
    await fetch("/report",{method:"POST",body:"ok"});
  } catch(error) {
    await fetch("/report",{method:"POST",body:String(error.stack || error)});
  }
};
