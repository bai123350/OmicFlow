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
  function editor(item, source, submit, project) {
    const fields = {};
    const form = element("div");
    const preview = element("div");
    const notice = element("p", source.name + " · 成功回执 " + item.receipt);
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
    const save = button("保存草稿并预览", () => {
      const draft = Object.fromEntries(Object.entries(fields).map(([key, input]) => [key, input.value]));
      preview.replaceChildren();
      submit({op:"preview", id:item.id, revision, draft}, result => {
        revision = result.revision;
        const consent = element("label");
        const agree = element("input");
        agree.type = "checkbox";
        consent.append(agree, "我已核对全文，同意仅在当前项目启用此版本。");
        const approve = button("批准并启用", () => {
          if (!agree.checked || !preview.contains(agree)) return;
          submit({op:"approve", id:item.id, revision:result.revision, digest:result.digest}, saved => {
            edit.replaceChildren();
            picker.value = "";
            status.textContent = saved.name + " 已在当前项目启用。可在技能设置中关闭或移除。";
          });
        });
        approve.disabled = true;
        agree.addEventListener("change", () => { approve.disabled = !agree.checked; });
        preview.append(element("h4", "SKILL.md · 第 " + revision + " 版"),
          element("pre", result.markdown), element("p", "SHA-256 · " + result.digest),
          element("p", "项目 · " + project), consent, approve);
        status.textContent = "已保存待审草稿。技能仅提供模型指令，工具和文件访问仍需原有授权。";
      });
    });
    edit.replaceChildren(notice, form, save, preview);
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
  for (const event of ["kagent:project-opened", "kagent:chat-session-changed", "kagent:workspace-left"]) {
    document.addEventListener(event, reset);
  }
  document.getElementById("workspace-settings").addEventListener("close", reset);
})();
