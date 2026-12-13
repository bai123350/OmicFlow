module.exports = async function checkExperimentRetry() {
  const get = id => document.getElementById(id);
  const check = (ok, message) => { if (!ok) throw Error(message); };
  async function waitFor(condition, message) {
    for (let i = 0; i < 150; i++) {
      const value = condition();
      if (value) return value;
      await new Promise(resolve => setTimeout(resolve, 20));
    }
    throw Error(message);
  }
  const input = get("chat-question");
  async function send(text) {
    if (text !== undefined) {
      input.value = text;
      input.dispatchEvent(new Event("input", {bubbles:true}));
    }
    get("chat-form").requestSubmit();
    return waitFor(() => window.chatRequests.shift(), "expected a chat submission");
  }
  const deepseek = {provider:"deepseek",model:"deepseek-chat"};
  const anthropic = {provider:"anthropic",model:"claude-sonnet-fixture"};
  async function retryAfterModelChange(question, mode, model, label) {
    const first = await send(question);
    const saved = {user:question,request_id:first.requestId,action:"research",mode,
      answer:"已保存本次请求。",evidence:[],source_urls:[]};
    // The desktop persisted the turn but the webview missed the reply.
    window.turns.push(saved);
    first.reject("回执连接中断");
    await waitFor(() => input.value === question && !input.readOnly, "restore the failed draft");
    const switching = window.KagentModels.select(model);
    window.modelWrites.shift().save();
    await switching;
    const retry = await send();
    check(retry.question === question && retry.projectPath === first.projectPath && retry.sessionId === first.sessionId &&
      retry.modelSelection.model === model.model && first.modelSelection.model !== model.model,
      label + " retries the unchanged draft in the same project and session with the new model");
    if (mode === "registered_experiment") {
      check(retry.requestId === first.requestId, label + " must reuse its saved run ID after a model switch");
      window.turns.pop(); // complete() appends the replayed turn to the fixture history.
    } else {
      check(retry.requestId !== first.requestId, "a model-selected reading needs a fresh ID after a model switch");
    }
    retry.complete({...saved,request_id:retry.requestId});
    await waitFor(() => !input.readOnly && !input.value, "deliver the retry and clear the draft");
    return saved;
  }

  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace({name:"实验重试",path:"C:\\Research\\Retries"});
    await waitFor(() => window.KagentChat.sessionId === 1 && !get("chat-model-toggle").disabled, "open the project chat");
    await window.KagentModels.configure(deepseek);
    const single = '数据集计算：{"name":"orders-r","input":"orders","params":{},"timeout_seconds":60}';
    const saved = await retryAfterModelChange(single, "registered_experiment", anthropic, "single experiment");
    const fresh = await send(single);
    check(fresh.requestId !== saved.request_id, "a deliberate new experiment after success gets a fresh ID");
    fresh.complete({...saved,request_id:fresh.requestId});
    await waitFor(() => !input.readOnly && !input.value, "deliver the new experiment");

    const group = '运行实验：{"name":"score","input":"test","params":{},"seeds":["1","2"],"timeout_seconds":10,"budget_seconds":20}';
    await retryAfterModelChange(group, "registered_experiment", deepseek, "seed group");
    await retryAfterModelChange("这篇研究的证据支持作者的解释吗？\n论文材料", "model", anthropic, "reading");
    await fetch("/report", {method:"POST",body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST",body:String(error.stack || error)});
  }
};
