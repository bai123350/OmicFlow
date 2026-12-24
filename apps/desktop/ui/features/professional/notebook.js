"use strict";

(() => {
  function el(tag, text = "", css = "") {
    const node = document.createElement(tag);
    node.className = css;
    node.textContent = text;
    return node;
  }
  function button(label, handler, id, css) {
    const node = el("button", label, css);
    if (id) node.id = id;
    node.type = "button";
    node.onclick = handler;
    return node;
  }
  function label(text, id, input) {
    const node = el("label", text);
    input.id = id;
    node.append(input);
    return node;
  }

  function mount(root, ctx) {
    const {tr, active, invoke, projectPath, sessionId} = ctx;
    const language = el("select"), host = el("select"), dir = el("input");
    language.add(new Option("Python 3", "python"));
    language.add(new Option("R", "r"));
    dir.placeholder = "/home/research/project";
    dir.autocomplete = "off";
    dir.spellcheck = false;
    const form = el("div", "", "nb-settings");
    form.append(label(tr("语言","Language"), "nb-language", language),
      label(tr("Linux 服务器","Linux server"), "nb-host", host),
      label(tr("远端工作目录","Remote working directory"), "nb-workdir", dir));
    const status = el("span", "", "lab-muted");
    status.setAttribute("role", "status");
    const message = el("p", "", "lab-error");
    message.setAttribute("role", "alert");
    const save = button(tr("保存笔记","Save notebook"), () => perform("save"), "nb-save");
    const reload = button(tr("重新读取","Reload"), () => load(language.value), "nb-reload");
    const reset = button(tr("重置内核","Reset kernel"), () => {
      if (window.confirm(tr("清除当前内核中的变量？保留已保存的代码和历史输出。",
        "Clear live variables? Saved code and previous output will remain."))) perform("reset");
    }, "nb-reset");
    const tools = el("div", "", "lab-row");
    tools.append(save, reload, reset, status);
    const variables = el("pre");
    variables.id = "nb-variables";
    const side = el("aside", "", "lab-panel lab-stack nb-side");
    side.append(el("h4",tr("内核变量","Kernel variables")),variables,
      el("p",tr("仅显示前 64 个变量。更改代码不会撤销已执行的操作。","Up to 64 variables. Editing code does not undo earlier actions."),"lab-muted"));
    const list = el("div","","lab-stack");
    const add = button(tr("＋ 添加单元","＋ Add cell"), () => {
      view.book.cells.push({id:crypto.randomUUID(), code:""});
      changed(view.book.cells.length - 1);
      renderCells();
      list.lastElementChild.querySelector(".nb-source").focus();
    }, "nb-add");
    const main = el("div","","lab-stack");
    main.append(list,add);
    const columns = el("div","","nb-columns");
    columns.append(main,side);
    root.classList.add("lab-stack");
    root.append(form, el("p", tr(
      "仅运行你信任的代码。点击运行会保存笔记，并在所选服务器以你的账号执行该单元，可读写远端文件。每个单元限时 60 秒。",
      "Only run trusted code. Run saves your work and executes one cell as your account on the selected server, with file access. Limit 60 seconds."
    ),"lab-muted"), tools, message, columns);

    let view, selected = "python", busy = false, dirty = false;
    const canLeave = () => !(busy && view) && (!dirty || window.confirm(tr("放弃尚未保存的分析代码？","Discard unsaved edits?")));
    ctx.beforeLeave(canLeave);
    language.onchange = () => load(language.value);
    host.onchange = dir.oninput = () => changed(0);

    function changed(index) {
      dirty = true;
      message.hidden = true;
      for (let i = index; i < view.book.cells.length; i++) {
        view.book.cells[i].output = null;
        list.children[i]?.querySelector(".nb-result")?.remove();
      }
      controls();
    }
    function controls() {
      const locked = busy || !view;
      language.disabled = reload.disabled = busy;
      host.disabled = dir.disabled = locked;
      save.disabled = locked || !dirty;
      add.disabled = locked || view.book.cells.length >= 32;
      reset.disabled = locked || dirty || !view.live;
      columns.hidden = !view;
      if (!busy && view) {
        status.textContent = [
          dirty ? tr("尚未保存","Unsaved") : view.revision ? tr("已保存","Saved") : tr("新笔记","New notebook"),
          view.live ? tr("内核已运行 ","Executed ") + view.live.count + tr(" 次"," cells") : tr("内核未启动","Kernel stopped"),
        ].join(" · ");
      }
      const ready = host.value && dir.value.startsWith("/") && !host.selectedOptions[0]?.disabled;
      [...list.children].forEach((panel, index) => {
        const input = panel.querySelector(".nb-source");
        input.disabled = locked;
        panel.querySelector(".nb-remove").disabled = locked || list.childElementCount < 2;
        const run = panel.querySelector(".nb-run");
        run.disabled = locked || !ready || !input.value.trim();
        run.textContent = dirty ? tr("保存并运行","Save & run") : tr("运行单元","Run cell");
        run.title = ready ? tr("运行第 ","Run cell ") + (index+1) : tr("请先选择服务器并填写远端绝对路径","Select a server and an absolute remote path first");
      });
    }

    function renderCells() {
      list.replaceChildren();
      view.book.cells.forEach((cell,index) => {
        const card = el("article", "", "lab-panel lab-stack nb-cell");
        const header = el("div", "", "lab-row");
        const title = tr("单元 ","Cell ") + (index+1);
        const run = button("", () => perform("run",cell.id), null, "lab-primary nb-run");
        const remove = button(tr("删除","Delete"), () => {
          if (cell.code && !window.confirm(tr("删除这个单元及后续输出？","Delete this cell and clear subsequent outputs?"))) return;
          view.book.cells.splice(index,1);
          changed(index);
          renderCells();
        }, null, "nb-remove");
        header.append(el("strong",title),run,remove);
        const input = el("textarea", "", "nb-source");
        input.value = cell.code;
        input.spellcheck = false;
        input.rows = Math.min(12,Math.max(3,cell.code.split("\n").length));
        input.placeholder = selected === "python" ? "values = [2, 5, 8]\nsum(values) / len(values)" : "values <- c(2, 5, 8)\nmean(values)";
        input.setAttribute("aria-label",title);
        input.oninput = () => { cell.code = input.value; changed(index); };
        card.append(header,input);
        const output = cell.output;
        if (output) {
          const result = el("div","","nb-result");
          const historical = output.epoch !== view.live?.epoch;
          const caption = historical ? tr("历史输出","Previous output") : tr("输出","Output");
          result.append(el("div",caption + " [" + output.count + "]","lab-muted"),
            el("pre",output.text || (output.ok ? tr("执行成功","Completed") : tr("执行失败","Failed")),
              output.ok ? "nb-output" : "nb-output lab-error"));
          if (output.image) {
            const plot = el("img","","nb-plot");
            plot.alt = title + tr(" 生成的图形"," plot");
            plot.src = "data:image/png;base64," + output.image;
            result.append(plot);
          }
          card.append(result);
        }
        list.append(card);
      });
      controls();
    }

    function render() {
      host.replaceChildren(new Option(tr("选择服务器","Select server"),""));
      for (const node of window.KagentFleet.nodes()) {
        if (!node.local) host.add(new Option(node.host, node.host));
      }
      const saved = view.book.host;
      if (saved && ![...host.options].some(option => option.value === saved)) {
        const missing = new Option(saved + tr("（未连接）"," (unavailable)"),saved);
        missing.disabled = true;
        host.add(missing);
      }
      host.value = saved;
      dir.value = view.book.workdir;
      variables.textContent = view.live?.variables || tr("暂无变量","No variables");
      renderCells();
    }

    function load(next) {
      if (!canLeave()) { language.value = selected; return; }
      dirty = false;
      view = null;
      selected = language.value = next;
      list.replaceChildren();
      variables.textContent = "";
      return perform("load");
    }
    function request(action) {
      return invoke("interactive_notebook",{projectPath,sessionId,request:{language:selected, action}});
    }
    async function perform(kind,id) {
      if (busy || !active()) return;
      busy = true;
      status.textContent = kind === "run" ? tr("正在运行…","Running…") : tr("正在同步…","Syncing…");
      message.hidden = true;
      controls();
      try {
        if (kind === "load") {
          view = await request({kind});
        } else {
          const epoch = view.live?.epoch;
          const changingServer = view.book.host !== host.value || view.book.workdir !== dir.value;
          if (dirty) {
            view = await request({kind:"save",revision:view.revision,host:host.value,workdir:dir.value,
              cells:view.book.cells.map(({id,code}) => ({id,code}))});
            dirty = false;
          }
          if (!active()) return;
          if (kind === "run" && !changingServer && epoch !== view.live?.epoch) {
            throw Error(tr("内核已变化。代码已保存，请确认运行环境后再次运行。","Kernel changed. Your edits were saved. Review the environment before running."));
          }
          if (kind === "run") view = await request({kind,id,revision:view.revision,epoch:view.live?.epoch || null});
          if (kind === "reset") view = await request({kind,revision:view.revision});
        }
        if (!active()) return;
        if (view.warning) {
          message.textContent = view.warning;
          message.hidden = false;
        }
        render();
      } catch (error) {
        if (!active()) return;
        message.textContent = String(error);
        message.hidden = false;
        if (!dirty && view) render();
        status.textContent = "";
      } finally {
        busy = false;
        if (active()) controls();
      }
    }
    load(selected);
  }

  window.OmicFlowLab.register({id:"notebook",title:["交互分析","Notebook"],mount});
})();
