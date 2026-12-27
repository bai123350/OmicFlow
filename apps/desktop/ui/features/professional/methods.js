"use strict";

window.OmicFlowLab.register({
  id:"methods", title:["方法复现","Methods"],
  mount(root,ctx) {
    const {tr,invoke,active,projectPath,sessionId}=ctx;
    const scope={projectPath,sessionId};
    const ask=request=>invoke("method_template",{...scope,request});
    const el=(tag,text="",className="")=>Object.assign(document.createElement(tag),{textContent:text,className});
    const group=(css,...items)=>{const node=el("div","",css);node.append(...items);return node;};
    const row=(...items)=>group("lab-row",...items);
    const stack=(...items)=>group("lab-stack",...items);
    const grid=(...items)=>group("methods-grid",...items);
    const note=text=>el("p",text,"lab-muted");
    const label=(text,control)=>{const node=el("label",text);node.append(control);return node;};
    function fold(title,child) {
      const d=el("details");
      d.append(el("summary",title),child);
      return d;
    }
    const error=el("p","","lab-error"), editor=stack(), preview=stack(), history=stack();
    error.role="alert";
    root.classList.add("lab-stack");
    root.append(note(tr("从论文和作者示例生成本地验证模板。执行时仅使用已登记的 Linux 脚本。只有单独核验入口时才读取公开仓库。",
      "Build checks from a paper and example. Only registered Linux scripts run. Reading a public entry file requires a separate action.")),
      editor,preview,error,history);
    let busy=false,dirty=false,recipes=[];
    const discard=()=>!dirty||window.confirm(tr("放弃尚未锁定的草稿？","Discard this unapproved draft?"));
    ctx.beforeLeave(discard);
    async function handle(fn) {
      if(!active()||busy)return;
      busy=true;
      error.textContent="";
      try {
        const result=fn();
        if(result) {root.inert=true;await result;}
      } catch(e) {
        if(active()) {error.textContent=String(e);error.scrollIntoView({block:"nearest"});}
      } finally {busy=false;root.inert=false;}
    }
    const button=(name,text,fn,primary=false)=>{
      const b=el("button",text,primary?"lab-primary":"");
      b.type="button";
      b.dataset.action=name;
      b.onclick=()=>handle(fn);
      return b;
    };
    const field=(name,value="",type="text")=>Object.assign(el("input"),{type,name,value,required:true});
    const menu=(name,options,value)=>{
      const select=el("select");
      select.name=name;
      for(const [key,title] of options) select.add(new Option(title,key));
      if(value!=null) select.value=value;
      return select;
    };
    const tick=(name,title)=>{
      const box=field(name,"","checkbox");
      box.required=false;
      const caption=el("label","","lab-row");
      caption.append(box,document.createTextNode(title));
      return [box,caption];
    };
    // Tauri can return a Recipe directly or nested in a JSON record.
    // Compare their contents independently of object key order.
    const canonical=value=>JSON.stringify(value,(_,v)=>v&&typeof v==="object"&&!Array.isArray(v)?
      Object.fromEntries(Object.keys(v).sort().map(k=>[k,v[k]])):v);
    const notify=field=>field.dispatchEvent(new Event("input",{bubbles:true}));
    const stageName=key=>key==="sample"?tr("样例","Example"):tr("复现实验","Replication");
    const states={
      unrun:tr("未运行","Not run"),pending:tr("等待回执","Pending"),running:tr("运行中","Running"),
      retired:tr("运行已清除","Run cleared"),invalid:tr("回执无法核验","Invalid receipt"),
      outside:tr("超出容差","Outside tolerance"),incomplete:tr("缺少实测指标","Missing metrics"),
      failed:tr("运行失败","Run failed"),timed_out:tr("超时","Timed out"),
      passed:tr("通过","Passed"),blocked:tr("样例回执不可用","Example unavailable"),
      review:tr("档案需复核","Review required"),
      same_input:tr("与样例数据相同","Same bytes as sample"),wrong_input:tr("输入摘要不符","Input hash mismatch"),
    };
    function summary(item) {
      const {input:p,draft:d}=item, r=p.recipe;
      const outputs=[...d.outputs,d.dataset_output].filter(Boolean).join(" · ");
      return stack(el("h4",p.paper),el("code",d.repository_revision),
        note([r.name,r.host,d.runtime,r.root+"/"+d.entry,p.timeout_seconds+" s"].join(" · ")),
        note(tr("脚本 SHA-256 ","Script SHA-256 ")+r.script_sha256),
        el("p",tr("输入与参数文件 ","Inputs and parameters ")+d.inputs.join(" · ")),
        el("p",tr("输出 ","Outputs ")+outputs),el("code",JSON.stringify(p.params)),
        el("p",tr("依赖要求 ","Requirements ")+d.dependencies),
        note(d.environment?tr("环境锁 ","Environment lock ")+d.environment:
          tr("环境未锁定，请另行检查包版本。已填的输入 SHA-256 在脚本启动前核对，未填写的样例摘要以回执为准。",
             "Verify packages separately. Supplied SHA-256 hashes are checked before launch. An unpinned sample uses the digest from the receipt.")),
        note(tr("模板 SHA-256 ","Template SHA-256 ")+item.digest),
        fold(tr("完整登记内容和附加输入","Registration and companion inputs"),el("pre",JSON.stringify(r,null,2))));
    }
    function verifySource(item){
      const path=el("input"),status=note("");
      path.value=item.draft.entry;
      path.oninput=()=>{status.textContent="";};
      return fold(tr("核对入口出处","Verify entry provenance"),stack(
        note(item.draft.repository_revision),
        label(tr("仓库内相对路径","Repository path"),path),
        note(tr("点击后向 raw.githubusercontent.com 发送仓库、提交和文件路径。只比对入口字节，不执行代码。依赖仍需另查。",
          "Send repository, commit and path to raw.githubusercontent.com. Compare entry bytes only. Dependencies require separate review.")),
        button("source",tr("同意读取此公开文件并核对","Allow reading this public file and compare"),async()=>{
          status.textContent="";
          const r=await ask({action:"source",digest:item.digest,path:path.value,approved:true});
          if(active())status.textContent=(r.matches?tr("入口一致","Entry matches"):tr("入口不符","Entry differs"))+" · "+r.sha256;
        }),status));
    }
    function verifyArtifact(item,key,result){
      const csv=el("input"),artifact=el("select"),metric=el("select"),column=el("input"),status=note("");
      csv.type="file";csv.accept=".csv";
      for(const name of result.csv)artifact.add(new Option(name,name));
      for(const a of item.draft[key])metric.add(new Option(a.name,a.name));
      for(const control of [csv,artifact,metric,column])control.oninput=()=>{status.textContent="";};
      return fold(tr("从产物独立复算均值","Recalculate a CSV mean"),stack(
        label(tr("回执产物","Receipt artifact"),artifact),label(tr("对应原件","Original CSV"),csv),
        label(tr("列名","Column"),column),label(tr("对照指标","Reported metric"),metric),
        button("verify-"+key,tr("核对摘要并复算","Verify bytes and recalculate"),async()=>{
          status.textContent="";
          const file=csv.files[0];
          if(!file||file.size>2*1024*1024)throw Error(tr("请选择不超过 2 MiB 的 CSV。","Select a CSV up to 2 MiB."));
          const text=new TextDecoder("utf-8",{ignoreBOM:true,fatal:true}).decode(await file.arrayBuffer());
          if(!active())return;
          const r=await ask({action:"artifact",stage:key,digest:item.digest,run_id:result.run_id,
            csv:{text,name:artifact.value,column:column.value,metric:metric.value}});
          if(active())status.textContent=[r.matches?tr("均值一致","Mean matches"):tr("均值与自报值冲突","Mean conflicts with reported value"),
            "n="+r.rows,tr("均值 ","Mean ")+r.mean,tr("自报 ","Reported ")+r.reported,"SHA-256 "+r.sha256].join(" · ");
        }),status));
    }
    function scenario(item,key,cursor) {
      const test=item.input[key],result=item[key];
      const status=result?.status;
      const section=stack(el("h4",stageName(key)+(status?" · "+states[status]:"")),
        note(test.input+" · "+item.input.recipe.inputs[test.input]),
        note(test.sha256?"SHA-256 "+test.sha256:tr("以回执记录样例输入摘要","Sample input hash from receipt")));
      section.classList.add("methods-case");
      section.dataset.stage=key;
      if(status)section.dataset.state=status;
      item.draft[key].forEach((a,i)=>{
        const got=result?.values?" · "+tr("实测 ","Observed ")+(result.values[i]??tr("缺失","Missing")):"";
        section.append(el("p",a.name+" = "+a.target+" ± "+a.tolerance+" "+a.unit+got));
      });
      if(!result)return section;
      section.append(note(tr("运行编号 ","Run ID ")+result.run_id));
      if(result.archive_version)section.append(note(tr("课题档案 v","Study record v")+result.archive_version));
      if(status==="review"){
        const reasons={
          removed:tr("原课题已删除。","The original study was deleted."),
          mismatch:tr("当前运行与归档回执不一致。","The run differs from its archived receipt."),
          warning:tr("请在原课题核对更正、撤回或关联依据的警告。","Check the original study for corrections, withdrawals or warnings about linked evidence."),
        };
        section.append(el("p",reasons[result.archive_issue]+" "+tr("保留实测值供回查，本次验证不能判为通过。",
          "Observed values remain visible for review. This check cannot pass."),"lab-error"));
      }
      if(result.input_sha256)section.append(note(tr("实测 SHA-256 ","Observed SHA-256 ")+result.input_sha256));
      if(result.values){
        section.append(note(!test.sha256?tr("数据版本未锁定","Dataset unpinned"):
          test.sha256===result.input_sha256?tr("数据版本一致","Dataset matches"):tr("数据版本不符","Dataset differs")),
          note(item.draft.environment?tr("已绑定环境锁","Environment lock bound"):tr("环境未独立核实","Environment unverified")),
          result.csv?.length?verifyArtifact(item,key,result):note(tr("没有可复算的独立 CSV 产物","No independent CSV to verify")));
      }
      const run=async(refresh)=>{
        try {
          if(refresh)await invoke("refresh_registered_experiment",{...scope,requestId:result.run_id});
          else await ask({action:"run",stage:key,digest:item.digest});
        } finally {if(active())await load(cursor);}
      };
      const actions=row();
      if((key==="sample"||item.sample.status==="passed")&&["pending","unrun"].includes(status)){
        actions.append(button("run-"+key,(status==="pending"?tr("按原编号重试","Retry original ID"):tr("远端运行","Run remotely"))+" · "+stageName(key),
          ()=>run(false),status==="unrun"));
      }
      if(["running","pending"].includes(status))actions.append(button("check-"+key,tr("核对回执","Check receipt"),()=>run(true)));
      if(actions.childElementCount)section.append(actions);
      return section;
    }
    const scenarios=(item,cursor)=>{
      const cases=grid(scenario(item,"sample",cursor));
      if(item.input.trial)cases.append(scenario(item,"trial",cursor));
      return cases;
    };
    function edit(saved=null) {
      preview.replaceChildren();
      editor.replaceChildren();
      dirty=Boolean(saved);
      if(!recipes.length){
        editor.append(note(tr("请先在「运行项目实验」登记脚本、输入文件和可选参数。",
          "Register a script, input files and options in Experiments first.")));
        return;
      }
      const paper=field("paper",saved?.paper);
      const repo=field("repository",saved?.repository);
      repo.placeholder="https://github.com/owner/repo";
      const commit=field("commit",saved?.commit);
      commit.pattern="[0-9a-fA-F]{40}";
      const deps=field("dependencies",saved?.dependencies);
      const method=menu("recipe",recipes.map(r=>[r.name,r.name]),saved?.recipe.name);
      const choices=stack(), script=stack();
      let read;
      function choose(previous) {
        const r=recipes[method.selectedIndex];
        const aliases=Object.entries(r.inputs).map(([k,v])=>[k,k+" · "+v]);
        const seconds=field("timeout",previous?.timeout_seconds??r.max_seconds,"number");
        Object.assign(seconds,{min:"1",max:r.max_seconds});
        const params=Object.entries(r.parameters).map(([name,values])=>
          [name,menu("param-"+name,values.map(v=>[v,v]),previous?.params[name])]);
        function test(key) {
          const old=previous?.[key];
          const alias=menu(key+"-input",aliases,old?.input);
          if(!old&&key==="trial")alias.selectedIndex=1;
          const hash=field(key+"-sha256",old?.sha256);
          hash.pattern="[a-f0-9]{64}";
          hash.required=key==="trial";
          hash.readOnly=Boolean(r.environment_lock);
          alias.onchange=()=>{hash.value=r.environment_lock?.inputs[alias.value]||"";};
          if(!old||hash.readOnly)alias.onchange();
          const expected=Object.assign(el("textarea"),{rows:3,name:key+"-expected",value:old?.expected??"",
            placeholder:"effect = 0 ± 0.4 °C\nsites = 10 count",required:true});
          const controls=stack(el("h4",stageName(key)),label(tr("输入","Input"),alias),
            label(key==="sample"?tr("SHA-256（未锁时可选）","SHA-256 (optional if unlocked)"):"SHA-256",hash),
            label(tr("预期指标 · 每行一个","Expected metrics · one per line"),expected));
          if(key==="sample") {
            const csv=Object.assign(el("textarea"),{name:"example-csv",rows:2,placeholder:"effect,sites\n0,10"});
            const units=field("units");
            units.required=false;
            units.placeholder="°C,count";
            const generate=button("from-csv",tr("生成精确匹配断言","Generate exact checks"),()=>{
              const lines=csv.value.trim().split(/\r?\n/);
              const columns=s=>s.split(",").map(v=>v.trim());
              const names=columns(lines[0]), values=columns(lines[1]||""), labels=columns(units.value);
              if(lines.length!==2||csv.value.includes('"')||names.length>16||new Set(names).size!==names.length||
                 values.length!==names.length||labels.length!==names.length||
                 names.some((name,i)=>!name||name.includes("=")||!labels[i]||
                 !/^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?$/.test(values[i])||!Number.isFinite(Number(values[i])))) {
                throw Error(tr("请粘贴无引号的表头和一行数值，并逐列填写单位。","Paste an unquoted header and a numeric row with one unit per column."));
              }
              if(expected.value.trim()&&!window.confirm(tr("替换当前样例断言？","Replace the current example checks?")))return;
              expected.value=names.map((name,i)=>name+" = "+values[i]+" ± 0 "+labels[i]).join("\n");
              notify(expected);
              expected.focus();
            });
            controls.append(fold(tr("从示例 metrics.csv 起草","Draft from example metrics.csv"),
              stack(label(tr("表头和一行数值","Header and one row"),csv),
                label(tr("各列单位，以逗号分隔","Units separated by commas"),units),row(generate))));
          }
          return {controls,read:()=>({input:alias.value,sha256:hash.value.trim(),expected:expected.value.trim()})};
        }
        const sample=test("sample"), trial=test("trial");
        const [enable,caption]=tick("enable-trial",tr("同时登记复现实验的独立输入和目标值","Specify separate replication data and targets"));
        enable.disabled=aliases.length<2;
        enable.checked=Boolean(previous?.trial);
        enable.onchange=()=>{trial.controls.hidden=!enable.checked;};
        enable.onchange();
        const version=r.environment_lock?.manifest?.python;
        if(!previous)deps.value=version?"Python "+version+" · "+r.environment_lock.manifest.profile:"";
        deps.placeholder=tr("解释器与包版本","Interpreter and package versions");
        script.replaceChildren();
        choices.replaceChildren(
          note([r.host,r.script,r.script_sha256].join(" · ")),
          grid(label(tr("每次运行时限（秒）","Timeout per run (s)"),seconds),...params.map(([name,box])=>label(name,box))),
          caption,
          note(tr("按「指标名 = 数值 ± 绝对容差 单位」录入示例或论文数据，省略容差时要求精确匹配。正式数据必须与样例不同。",
            "Enter metric = value ± absolute tolerance unit. Omitting tolerance means exact equality. Replication requires a distinct input.")),
          grid(sample.controls,trial.controls),script);
        if(enable.disabled)choices.prepend(note(tr("当前脚本只登记了一个输入，可先验证样例。","Only one input is registered. You can verify the example.")));
        if(!r.environment_lock)choices.prepend(row(button("dependencies",tr("从已有环境快照起草依赖","Draft requirements from snapshot"),async()=>{
          const saved=await invoke("experiment_packages",{...scope,request:{action:"load",expected_recipe:r}});
          if(!active())return;
          if(!saved)throw Error(tr("请先在实验面板采集依赖快照。","Capture a package snapshot in Experiments first."));
          const {manifest:m,sha256}=saved.profile;
          const version=m.language+" "+m.version+" · SHA-256 "+sha256;
          const all=version+" · "+Object.entries(m.packages).map(([k,v])=>k+"=="+v).join(", ");
          if(deps.value.trim()&&!window.confirm(tr("替换依赖要求？","Replace requirements?")))return;
          deps.value=all.length<=2048?all:version;
          notify(deps);
          script.replaceChildren(fold(tr("环境快照中的全部包","All observed packages"),el("pre",JSON.stringify(m.packages,null,2))));
        })));
        read=()=>({paper:paper.value.trim(),repository:repo.value.trim(),commit:commit.value.trim().toLowerCase(),
          dependencies:deps.value.trim(),recipe:r,timeout_seconds:seconds.valueAsNumber,
          params:Object.fromEntries(params.map(([k,v])=>[k,v.value])),sample:sample.read(),trial:enable.checked?trial.read():null});
      }
      method.onchange=()=>choose(null);
      choose(saved);
      const inspect=button("inspect",tr("读取远端登记脚本","Inspect remote script"),async()=>{
        const result=await invoke("registered_experiment_script",{...scope,expectedRecipe:read().recipe});
        if(active())script.replaceChildren(el("pre",result.source));
      });
      const create=button("draft",tr("生成验证模板","Draft checks"),()=>{
        for(const box of editor.querySelectorAll("input,textarea")){
          if(!box.closest("[hidden]")&&!box.reportValidity())return;
        }
        return propose(read());
      },true);
      editor.append(group("lab-panel lab-stack",el("h3",tr("从论文方法提取验证条件","Design verification checks")),
        label(tr("论文标识、页码或结果表","Paper reference, page or table"),paper),
        grid(label(tr("GitHub 仓库","GitHub repository"),repo),label(tr("提交 SHA（40 位）","Commit SHA (40 characters)"),commit)),
        grid(label(tr("已登记实验","Registered experiment"),method),label(tr("依赖与版本要求","Required versions"),deps)),
        choices,row(inspect,create)));
      editor.oninput=editor.onchange=()=>{dirty=true;preview.replaceChildren();};
    }
    async function propose(input) {
      const {draft,nonce,digest}=await ask({action:"draft",input});
      if(!active())return;
      const item={draft,input,digest};
      const [check,caption]=tick("reviewed",tr("我已核对仓库版本、登记脚本、数据、依赖、单位和断言",
        "I checked the revision, registered script, inputs, dependencies, units and assertions"));
      const lock=button("lock",tr("确认并锁定模板","Approve and lock"),async()=>{
        await ask({action:"lock",input,nonce,digest});
        if(!active())return;
        edit();
        await load();
        if(active())history.scrollIntoView({block:"start"});
      },true);
      lock.disabled=true;
      check.onchange=()=>{lock.disabled=!check.checked;};
      preview.replaceChildren(group("lab-panel lab-stack",el("h3",tr("审阅模板","Review contract")),
        summary(item),scenarios(item),
        note(tr("仓库版本与脚本的对应关系须自行核对。锁定后保留记录，运行另行确认。",
          "Verify that the registered file matches the commit. Locking preserves a record. Launches require separate approval.")),
        caption,row(lock)));
      preview.scrollIntoView({block:"start"});
    }
    async function load(before=null) {
      const entries=await ask({action:"list",before});
      if(!active())return;
      const buttons=row(el("h3",tr("已审阅模板","Reviewed templates")),
        button("refresh",tr("刷新","Refresh"),()=>load(before)));
      if(before)buttons.append(button("latest",tr("最新","Latest"),()=>load()));
      if(entries.length===15)buttons.append(button("older",tr("更早","Older"),()=>load(entries.at(-1).seq)));
      history.replaceChildren(buttons,note(tr("样例通过只说明示例符合预期。复现实验通过仅覆盖本模板登记的输入和指标。清除运行后无法重新核验。",
        "An example passing only validates that example. Replication covers the selected inputs and metrics. Clearing a run removes its evidence.")));
      for(const item of entries){
        const copy=button("copy",tr("复制为新草稿","Copy as new draft"),()=>{
          const r=recipes.find(v=>v.name===item.input.recipe.name);
          if(!r||canonical(r)!==canonical(item.input.recipe))throw Error(tr("脚本或登记配置已变化，请从新登记重新起草。","Registration changed. Create a fresh draft."));
          if(!discard())return;
          edit(item.input);
          editor.scrollIntoView({block:"start"});
        });
        history.append(group("lab-panel lab-stack",row(el("h3",item.input.paper),copy),
          note(new Date(item.created*1000).toLocaleString()+" · "+item.input.recipe.host+" · "+item.input.timeout_seconds+" s"),
          fold(tr("查看输入输出与版本","View inputs, outputs and versions"),summary(item)),verifySource(item),scenarios(item,before)));
      }
    }
    return handle(async()=>{
      recipes=await invoke("experiment_recipes",{projectPath});
      if(active()){edit();await load();}
    });
  },
});
