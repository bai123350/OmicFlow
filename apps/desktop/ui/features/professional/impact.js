"use strict";

(() => {
  const sha=s=>typeof s==="string"&&/^[a-f0-9]{64}$/i.test(s);
  const list=v=>Array.isArray(v)?v:[];
  const key=id=>"v"+id;
  const derived=new Set(["validation","observation","briefing","analysis"]);
  const available=v=>v && sha(v.digest)&&v.data&&!v.data.hidden&&!v.data.damaged&&!v.data.pending;
  function verified(v) {
    if (!available(v)||v.kind!=="analysis")return false;
    const d=v.data,r=d.receipt,lock=d.recipe?.environment_lock;
    return !d.binding_unverified&&r?.status==="succeeded" && sha(r.input_sha256)&&
      (d.expected_input_sha256==null||d.expected_input_sha256===r.input_sha256)&&
      sha(r.script_sha256)&&r.script_sha256===d.recipe?.script_sha256&&
      (!lock||(sha(lock.sha256)&&lock.sha256===r.environment?.sha256));
  }

  // Versioned edges are strictly backward. Only typed evidence and exact artifact
  // locators create an edge. A note or caption that happens to match cannot do so.
  function build(versions,paper,tr=(zh,en)=>en) {
    const index=new Map(versions.map(v=>[v.id,v]));
    const nodes=new Map(),changes=new Map(),conclusions=[],sections=[];
    const change=(id,label,kind)=>{if(!changes.has(id))changes.set(id,{id,label,kind});};
    function node(id,label) {
      const n={id,label,parents:new Set(),changes:new Set(),missing:[],notes:[],warnings:[]};
      nodes.set(id,n);return n;
    }
    for(const v of [...versions].sort((a,b)=>a.id-b.id)){
      const d=v.data??{},title=d.recipe?.name||d.question||v.kind;
      const n=node(key(v.id),key(v.id)+" · "+String(title).slice(0,160));
      if(!available(v)){n.missing.push(n.label);continue;}
      if(d.validation_warning)n.warnings.push(d.validation_warning);
      if(derived.has(v.kind)) {
        for(const edge of list(d.evidence)){
          const parent=index.get(edge?.version);
          if(!available(parent)||parent.id>=v.id||edge.digest!==parent.digest){
            n.missing.push(tr("依据版本待核 ","Unverified evidence ")+key(edge?.version??"?"));continue;
          }
          n.parents.add(key(parent.id));
        }
      }
      if(v.kind==="analysis"){
        if(!verified(v)){n.missing.push(tr("缺有效分析回执","Unavailable analysis receipt"));continue;}
        const {recipe,receipt}=d;
        // A shared input scenario is explicitly by content; a script scenario is
        // scoped to the exact host, directory, filename AND captured script hash.
        const input="input:"+receipt.input_sha256;
        const script="script:"+JSON.stringify([recipe.host,recipe.root,recipe.script,receipt.script_sha256]);
        if([recipe.host,recipe.root,recipe.script].every(s=>typeof s==="string"&&s)){
          change(script,tr("入口脚本 · ","Entry script · ")+recipe.host+" "+recipe.root+"/"+recipe.script+" · "+receipt.script_sha256,"script");
          n.changes.add(script);
        }else n.missing.push(tr("没有脚本定位","No script location"));
        change(input,tr("共用输入内容 · ","Shared input content · ")+receipt.input_sha256,"input");
        n.changes.add(input);
      }
      if(derived.has(v.kind)&&v.kind!=="analysis"){
        if(!n.parents.size&&!n.missing.length)n.missing.push(tr("没有可核实的依据链","No verifiable evidence chain"));
        conclusions.push(n);
      }
      if(v.kind!=="notice"&&v.kind!=="peer_review"){
        change(n.id,tr("版本 · ","Version · ")+n.label+" · "+v.digest,"version");
        n.changes.add(n.id);
      }
    }
    const sources=list(paper.sources).concat(list(paper.additional_sources));
    function attach(n,source) {
      if(!source || source.kind==="manual"){
        n.notes.push(tr("手工或未绑定的来源，不据此推断依赖","Manual or unbound source. No inferred edge."));return;
      }
      const v=index.get(source.version);
      if(!available(v)||source.digest!==v.digest||source.kind!==v.kind){
        n.missing.push(tr("找不到同一固定版本 ","Missing pinned version ")+key(source.version));return;
      }
      const citable=sources.some(s=>["version","digest","kind","locator","label","url"].every(k=>source[k]===s[k]));
      if(source.kind==="analysis"){
        if(!verified(v)||source.url!==""||!list(v.data.receipt.artifacts).some(a=>sha(a.sha256)&&
           a.name===source.label && source.locator===v.origin+"/"+a.name+" SHA-256 "+a.sha256)){
          n.missing.push(tr("分析制品定位或摘要不符 ","Artifact or digest mismatch ")+key(v.id));return;
        }
        if(!citable)n.warnings.push(tr("原制品可定位，当前引用资格待核","Original artifact located. Current citation status requires review."));
      }else if(!citable){
        n.missing.push(tr("来源当前不可核对 ","Source unavailable ")+key(v.id));return;
      }
      n.parents.add(key(v.id));
    }
    const revision=paper.current?.revision;
    for(const [i,section] of list(paper.current?.draft?.sections).entries()){
      const title=tr("稿件 v","Draft v")+revision+" · §"+(i+1)+" "+section.heading;
      const displayIds=[];
      for(const [j,display] of list(section.displays).entries()){
        const figure=node("s"+i+"d"+j,title+" · "+display.kind+" "+(j+1)+" "+display.caption);
        if(display.output)figure.missing.push(tr("笔记输出不含此分析的直接绑定","Notebook snapshot has no direct analysis binding"));
        else attach(figure,display.source);
        displayIds.push(figure.id);
      }
      const n=node("s"+i,title);
      for(const id of displayIds)n.parents.add(id);
      for(const source of list(section.citations))attach(n,source);
      if(!n.parents.size&&!n.missing.length)n.notes.push(tr("本节未绑定可计算的依据","Section has no linked evidence"));
      const text="text:"+n.id;
      n.changes.add(text);
      change(text,tr("仅改说明 · ","Wording only · ")+title,"text");
      sections.push(n);
    }
    return {nodes,changes,targets:sections.concat(conclusions.reverse())};
  }

  function preview(graph,targetId,changeId) {
    const selected=graph.changes.get(changeId);
    if(!selected||!graph.targets.some(n=>n.id===targetId))throw Error("Unknown impact selection");
    const scope=new Set(),queue=[targetId];
    while(queue.length){
      const id=queue.pop();
      if(scope.has(id))continue;
      scope.add(id);
      for(const parent of graph.nodes.get(id).parents)queue.push(parent);
    }
    const rows=new Map();
    for(const n of graph.nodes.values()){
      if(!scope.has(n.id))continue;
      const causes=[...n.parents].map(id=>rows.get(id));
      const via=causes.filter(p=>["direct","indirect"].includes(p.state)).map(p=>p.label);
      const missing=n.missing.length>0||causes.some(p=>p.incomplete);
      let state="retain";
      if(n.changes.has(changeId))state=selected.kind==="text"?"text":"direct";
      else if(via.length)state="indirect";
      else if(missing)state="missing";
      else if((!n.parents.size&&n.notes.length)||(causes.length&&causes.every(p=>p.state==="unlinked")))state="unlinked";
      rows.set(n.id,{id:n.id,label:n.label,state,via,incomplete:missing,notes:[...n.notes,...n.missing,...n.warnings]});
    }
    return [...rows.values()];
  }

  if(typeof module==="object"&&module.exports){module.exports={build,preview};return;}
  window.OmicFlowLab.register({
    id:"impact",title:["变更影响","Change impact"],
    async mount(root,{tr,active,invoke,projectPath,sessionId}){
      root.classList.add("lab-stack");
      const scope={projectPath,sessionId};
      const readPaper=revision=>invoke("manuscript_workspace",{...scope,request:{action:"read",revision}});
      const readPage=before=>invoke("study_archive",{...scope,before,history:true});
      function el(tag,text="",cls=""){
        const e=document.createElement(tag);e.textContent=text;e.className=cls;return e;
      }
      function select(name,label){
        const l=el("label",label),e=el("select");
        e.name=name;l.append(e);root.append(l);return e;
      }
      root.append(el("h3",tr("从固定结论回查需复核的依据","Trace a saved conclusion back to the evidence to review")),
        el("p",tr("仅预览已绑定的依赖，不启动运行、不改稿。脚本按节点、路径和摘要匹配。输入按完整内容摘要匹配，包括同内容的所有副本。",
          "Read-only. No execution or manuscript edits. Scripts match by host, path and hash. Input content includes all copies with the same digest."),"lab-muted"));
      const revision=select("revision",tr("稿件快照","Manuscript snapshot"));
      const info=el("p","","lab-muted");root.append(info);
      const target=select("target",tr("目标章节或课题结论","Target section or study conclusion"));
      const source=select("change",tr("假设变更的来源","Proposed change"));
      const button=el("button",tr("预览复核范围","Preview review scope"),"lab-primary");
      button.type="button";button.disabled=true;
      const output=el("div","","lab-stack");output.setAttribute("role","status");
      root.append(button,output);
      const first=await readPage(null);
      if(!active())return;
      if(!first.active){output.textContent=tr("请先选择课题。","Select a study first.");return;}
      const versions=[...first.versions];
      const same=page=>page.active===first.active&&page.revision===first.revision;
      const changed=tr("课题或版本已变化，请重新打开页面。","Study or revision changed. Reopen the page.");
      let page=first;
      for(let i=1;page.more;i++){
        if(i>=100||!page.versions.length)throw Error(tr("历史记录过多，无法完整预览。","Too much history to produce a complete preview."));
        page=await readPage(page.versions.at(-1).id);
        if(!active())return;
        if(!same(page))throw Error(changed);
        versions.push(...page.versions);
      }
      let graph,token=0;
      const labels={
        direct:tr("直接复核","Direct review"),indirect:tr("间接复核","Indirect review"),
        retain:tr("保留","Retain"),missing:tr("依据缺失或待核","Missing or unresolved evidence"),
        text:tr("仅改说明","Wording only"),unlinked:tr("未建立依赖","No verified dependency")
      };
      async function load(number){
        const activeRequest=++token;
        output.replaceChildren();button.disabled=true;
        target.replaceChildren();source.replaceChildren();
        try{
          const paper=await readPaper(number);
          if(!active()||token!==activeRequest)return;
          if(!revision.options.length){
            for(const version of list(paper.versions))revision.add(new Option("v"+version.revision+" · "+version.created,String(version.revision)));
            if(!revision.options.length)revision.add(new Option(tr("尚无稿件","No saved manuscript"),""));
          }
          graph=build(versions,paper,tr);
          info.textContent=tr("课题 #","Study #")+first.active+" · "+tr("档案版本 ","Archive revision ")+first.revision+
            (paper.current?" · SHA-256 "+paper.current.digest:"");
          for(const n of graph.targets)target.add(new Option(n.label,n.id));
          for(const kind of ["script","input","version","text"]){
            for(const c of graph.changes.values())if(c.kind===kind)source.add(new Option(c.label,c.id));
          }
          button.disabled=!target.options.length||!source.options.length;
          if(button.disabled)output.textContent=tr("缺少可查询的结论或来源。","No traceable target or source.");
        }catch(error){if(active()&&activeRequest===token)output.textContent=String(error);}
      }
      revision.onchange=()=>load(Number(revision.value));
      target.onchange=source.onchange=()=>{token++;output.replaceChildren();button.disabled=false;};
      button.onclick=async()=>{
        const request=++token;
        output.replaceChildren();button.disabled=true;
        try{
          const latest=await readPage(null);
          if(!active()||request!==token)return;
          if(!same(latest))throw Error(changed);
          const rows=preview(graph,target.value,source.value);
          if(!rows.some(r=>["direct","indirect","text"].includes(r.state)))
            output.append(el("p",tr("未找到通往目标的已核实路径。","No verified path to the target."),"lab-muted"));
          for(const r of rows){
            const box=el("div","","lab-panel");box.dataset.state=r.state;
            box.append(el("strong",labels[r.state]+" · "+r.label));
            if(r.via.length)box.append(el("p",tr("经由 ","Via ")+r.via.join(" / ")));
            if(r.incomplete)box.append(el("p",tr("依赖链不完整，需人工核对。","Incomplete chain. Check manually."),"lab-error"));
            for(const note of r.notes)box.append(el("p",note,"lab-muted"));
            output.append(box);
          }
        }catch(error){if(active()&&request===token)output.textContent=String(error);}
        finally{if(active()&&request===token)button.disabled=false;}
      };
      await load(null);
    }
  });
})();
