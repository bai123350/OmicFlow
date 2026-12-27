"use strict";

(() => {
  const panel = document.getElementById("workflow-skill");
  function element(tag, text = "") {
    const node = document.createElement(tag);
    node.textContent = text;
    return node;
  }
  const controls = element("fieldset");
  const picker = element("select");
  const edit = element("div");
  const status = element("p");
  status.setAttribute("role", "status");
  picker.setAttribute("aria-label", "选择成功工作流回执");
  controls.append(picker, edit);
  panel.append(controls, status);
  let generation = 0;

  function reset() {
    ++generation;
    controls.disabled = false;
    edit.replaceChildren();
    picker.replaceChildren();
    status.textContent = "";
    panel.open = false;
  }
  function button(title, action) {
    const button = element("button", title);
    button.type = "button";
    button.addEventListener("click", action);
    return button;
  }
  const roles = {counter:"反证", condition:"适用条件", support:"支持"};
  const describe = check => check.pass ? "通过" : [
    check.missing && "缺少要求", check.prohibited && "出现禁用语"
  ].filter(Boolean).join("、");
  function comparison(data) {
    const section = element("section");
    const {report, baseline} = data;
    const titles = {description:"技能说明", inputs:"输入要求", procedure:"执行步骤", failures:"失败案例与处理"};
    section.append(element("h4", "指令文字检查 · 基线 v" + report.baseline_revision),
      element("p", "本次未运行模型或执行工作流。本机逐条检查指令短语，忽略大小写。结果只反映文字覆盖，不代表模型实际回答质量。"));
    if (report.dataset.no_rule) section.append(element("p", report.dataset.no_rule + " 条留出样例未填写检查短语，已排除。"));
    if (report.checks.length) {
      if(report.independent) section.append(element("p","按材料复核后 "+report.independent.before+" → "+report.independent.after+" / "+report.independent.count+" · 未检查或待复核样例仅保留原分数"));
      section.append(element("strong", "满足要求 " + report.before + " → " + report.after +
        " / " + report.checks.length + " · 退步 " + report.regressions));
      for (const test of [...report.checks].sort((a,b) => Number(b.regression)-Number(a.regression))) {
        const title = (test.regression ? "退步 · " : "") + roles[test.role] + " · " + test.label + " v" + test.revision;
        const result = element("p");
        const replay = test.historical_replay == null ? "轨迹不全，无法判断" : test.historical_replay ? "通过" : "存在偏差";
        result.append(element("strong", title), " · " + describe(test.before) + " → " + describe(test.after));
        if(test.overlap&&!test.overlap.eligible)result.append(" · 仅计原分数，请在质量评估查看材料重叠情况");
        if (test.require) result.append(" · 必须出现「" + test.require + "」");
        if (test.avoid) result.append(" · 不得出现「" + test.avoid + "」");
        result.append(" · 原回执 #" + test.source + " 的历史回放" + (test.historical_replay == null ? "，" : "") + replay);
        section.append(result);
      }
    } else {
      section.append(element("p", "暂无带技能短语的留出样例，本次不评分。可在质量评估页添加样例。"));
    }
    const changes = element("details");
    changes.append(element("summary", "基线原文 · 变更字段 " + (report.changed.map(key => titles[key]).join("、") || "无")));
    changes.append(element("pre", data.baseline_markdown),element("p", "基线 SHA-256 · " + data.baseline_digest));
    changes.append(element("p", "上版草稿摘要 · " + data.parent), element("p", "样例集摘要 · " + report.dataset.key));
    section.append(changes);
    return section;
  }
  function answerEditor(preview, result, send, lock) {
    const {report, baseline_digest} = result.comparison;
    const section = element("section");
    preview.append(section);
    const heading = element("h4", "实际回答对照 · 未评测");
    section.append(heading);
    if (!report.checks.length) return;
    const form = element("details");
    form.append(element("summary","录入两次独立运行的脱敏回答（可选）"),
      element("p","使用相同留出输入分别运行基线和候选。为两次运行指定不同的匿名代号，只用字母、数字、下划线或短横线。两栏均留空的样例不计分。"),
      element("p","程序只检查已录入回答中的短语，无法验证外部运行或语义。仅保存匿名代号、摘要和结果，不保存回答正文。"));
    function input(parent, label, name, rows=3) {
      const field = element("textarea"), wrap = element("label",label);
      field.rows=rows;field.maxLength=rows===1?48:6000;field.name=name;
      wrap.append(field);parent.append(wrap);return field;
    }
    const base = input(form,"基线运行 · "+baseline_digest.slice(0,12),"baseline_run",1);
    const candidate = input(form,"候选运行 · "+result.digest.slice(0,12),"candidate_run",1);
    const pairs = report.checks.map(test => {
      const row = element("details");
      row.append(element("summary", roles[test.role]+" · "+test.label+" v"+test.revision+" · "+test.hash.slice(0,12)));
      form.append(row);
      return {test,old:input(row,"基线回答","baseline"),next:input(row,"候选回答","candidate")};
    });
    const label=element("label"),confirmed=element("input");
    confirmed.type="checkbox";confirmed.name="confirmed";
    label.append(confirmed,"我已核对两个版本和相同输入，确认两份回答来自独立运行并已脱敏。");
    const save=button("核对实际回答",()=>{
      if(!confirmed.checked)return;
      const supplied=pairs.map(({test,old,next})=>({hash:test.hash,revision:test.revision,
        baseline:old.value.trim(),candidate:next.value.trim()})).filter(r=>r.baseline||r.candidate);
      send({baseline_run:base.value.trim(),candidate_run:candidate.value.trim(),confirmed:true,
        baseline_digest,dataset:report.dataset.key,pairs:supplied}, show);
    });
    save.name="answers";save.disabled=true;
    const cancel=button("清空并跳过",()=>{
      for(const field of form.querySelectorAll("textarea"))field.value="";
      form.open=confirmed.checked=false;save.disabled=true;lock(false);
    });
    form.oninput=e=>{
      if(e.target!==confirmed)confirmed.checked=false;
      save.disabled=!confirmed.checked;lock(true);
    };
    form.append(label,save,cancel);section.append(form);
    function show(data) {
      const r=data.report;
      form.remove();
      heading.textContent="实际回答对照 · 人工录入 · "+r.baseline_run+" → "+r.candidate_run;
      section.append(element("strong","回答满足要求 "+r.before+" → "+r.after+" / "+r.count+
        " · 退步 "+r.regressions+" · 未评测 "+(r.total-r.count)),
        element("p","仅按脱敏回答核对短语，未验证外部运行和语义。"));
      const byHash=new Map(r.checks.map(t=>[t.hash,t]));
      if(r.independent)section.append(element("p","按材料复核后 "+r.independent.before+" → "+r.independent.after+" / "+r.independent.count));
      for(const test of [...report.checks].sort((a,b)=>Number(!!byHash.get(b.hash)?.regression)-Number(!!byHash.get(a.hash)?.regression))){
        const check=byHash.get(test.hash);
        const change=check?.regression?"退步 · ":check&&!check.before.pass&&check.after.pass?"改善 · ":"";
        const row=element("p");
        row.append(element("strong",change+roles[test.role]+" · "+test.label+" v"+test.revision),
          check?" · "+describe(check.before)+" → "+describe(check.after):" · 未评测");
        section.append(row);
      }
      section.append(element("p","回答对照摘要 · "+data.hash));
      lock(false);
    }
  }
  function editor(item, source, submit, project) {
    const fields = {};
    const form = element("div");
    const preview = element("div");
    const notice = element("p", source.name + " · 成功回执 " + item.receipt);
    const dataset = source.dataset;
    const info = element("div");
    if (dataset) info.append(element("p", "课题 " + (dataset.study ?? "—") + " · 可用训练要求 " + dataset.training +
      " 条 · 留出检查 " + dataset.holdout + " 条 · 材料复核后可用 " + (dataset.eligible??"—") + " 条"));
    if (source.history?.length) {
      const history = element("details");
      history.append(element("summary", "最近的候选版本"));
      for (const row of source.history) {
        history.append(element("p", "v" + row.revision + (row.approved ? " · 已批准" : " · 待审记录") +
          (row.count ? " · " + row.before + " → " + row.after + " / " + row.count + " · 退步 " + row.regressions : " · 未评分") +
          " · " + row.digest.slice(0,12)));
        const a=row.answers;
        history.append(element("p",a?"实际回答 "+a.before+" → "+a.after+" / "+a.count+" · 退步 "+a.regressions:"实际回答未评测"));
      }
      info.append(history);
    }
    let revision = source.revision;
    for (const [field, title, rows] of [
      ["description", "技能说明", 2], ["inputs", "输入要求", 3],
      ["procedure", "执行步骤", 6], ["failures", "失败案例与处理", 3]
    ]) {
      const label = element("label", title);
      const input = fields[field] = element("textarea");
      input.name = field;
      input.rows = rows;
      input.value = source.draft[field];
      input.addEventListener("input", () => {
        preview.replaceChildren();
        status.textContent = "有未保存的修改，请重新预览。";
      });
      label.append(input);
      form.append(label);
    }
    const draft = () => Object.fromEntries(Object.entries(fields).map(([key, input]) => [key, input.value]));
    const suggest = button("从训练要求补充草稿", () => {
      preview.replaceChildren();
      submit({op:"suggest", id:item.id, revision, draft:draft(), dataset:dataset.key}, result => {
        for (const [key, input] of Object.entries(fields)) input.value = result.draft[key];
        status.textContent = result.applied.length ?
          "已补充训练要求，请检查失败案例并重新预览。" + result.applied.map(r => r.label + " v" + r.revision).join("、") :
          "草稿已包含全部可用训练要求。";
      });
    });
    const save = button("保存草稿并预览", () => {
      preview.replaceChildren();
      submit({op:"preview", id:item.id, revision, draft:draft(), dataset:dataset?.key}, result => {
        revision = result.revision;
        const consent = element("label");
        const agree = element("input");
        agree.type = "checkbox";
        agree.name = "approve";
        let answer_hash;
        consent.append(agree, "我已核对全文，同意仅在当前项目启用此版本。");
        const approve = button("批准并启用", () => {
          if (!agree.checked || !preview.contains(agree)) return;
          submit({op:"approve", id:item.id, revision:result.revision, digest:result.digest,answer_hash}, saved => {
            edit.replaceChildren();
            picker.value = "";
            status.textContent = saved.name + " 已在当前项目启用。可在技能设置中关闭或移除。";
          });
        });
        approve.disabled = true;
        approve.name="approve";
        agree.addEventListener("change", () => { approve.disabled = !agree.checked; });
        if (result.comparison) {
          preview.append(comparison(result.comparison));
          answerEditor(preview,result,(submission,show)=>{
            submit({op:"answers",id:item.id,revision:result.revision,digest:result.digest,submission},data=>{
              answer_hash=data.hash;show(data);
              status.textContent="已保存本版回答对照，请重新核对后批准。";
            });
          },pending=>{
            agree.checked=false;agree.disabled=pending;approve.disabled=true;
          });
        }
        preview.append(element("h4", "SKILL.md · 第 " + revision + " 版"),
          element("pre", result.markdown), element("p", "SHA-256 · " + result.digest),
          element("p", "项目 · " + project), consent, approve);
        status.textContent = "已保存待审草稿。技能仅提供模型指令，工具和文件访问仍需原有授权。";
      });
    });
    edit.replaceChildren(notice, info, form, save);
    if (dataset?.training) edit.append(suggest);
    edit.append(preview);
  }

  panel.addEventListener("toggle", () => {
    if (!panel.open) return reset();
    const ticket = ++generation;
    const projectPath = history.state?.project?.path;
    const sessionId = window.KagentChat.sessionId;
    picker.hidden = true;
    if (!projectPath || !sessionId) {
      status.textContent = "请先打开项目和科研会话。";
      return;
    }
    const current = () => panel.open && ticket === generation && sessionId === window.KagentChat.sessionId &&
      projectPath === history.state?.project?.path;
    async function submit(request, show) {
      if (!current() || controls.disabled) return;
      controls.disabled = true;
      status.textContent = "处理中…";
      try {
        const result = await window.__TAURI__.core.invoke("workflow_skill", {projectPath, sessionId, request});
        if (current()) { status.textContent = ""; show(result); }
      } catch (error) {
        if (current()) status.textContent = String(error);
      } finally {
        if (current()) controls.disabled = false;
      }
    }
    submit({op:"list"}, items => {
      picker.hidden = !items.length;
      status.textContent = items.length ? "选择本会话的成功回执。草稿仅提取工作流指令和专家分工。" :
        "当前项目和会话还没有可用回执。请先完成一次工作流，所有步骤均成功后可生成草稿。";
      picker.replaceChildren(new Option("选择成功工作流回执", ""),
        ...items.map(item => new Option(item.title + " · " + item.steps + " 步 · " + item.created + " UTC · #" + item.id, item.id)));
      picker.onchange = () => {
        const item = items.find(row => row.id === Number(picker.value));
        edit.replaceChildren();
        if (item) submit({op:"open", id:item.id}, source => editor(item, source, submit, projectPath));
      };
    });
  });
  for (const event of ["kagent:project-opened", "kagent:chat-session-changed", "kagent:study-changed", "kagent:workspace-left"]) {
    document.addEventListener(event, reset);
  }
  document.getElementById("workspace-settings").addEventListener("close", reset);
})();
