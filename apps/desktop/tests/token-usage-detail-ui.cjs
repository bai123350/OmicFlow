module.exports = async function checkTokenUsageDetails() {
  const get = id => document.getElementById(id);
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const check = (ok, reason) => { if (!ok) throw Error(reason); };
  const project = "a".repeat(64);
  const previous = window.__TAURI__.core.invoke;
  const queries = [];
  const totals = (calls, remote_calls = 0) => ({
    calls, remote_calls, reported_calls: calls, input: calls * 3, output: calls * 2, cached: 0
  });
  let hold = false;
  let release;
  window.__TAURI__.core.invoke = async (name, args) => {
    if (name !== "read_token_usage") return previous(name, args);
    queries.push(args);
    const {workspace, session_id, page} = args.selection;
    let groups;
    let calls;
    let more = false;
    if (!workspace) {
      groups = [
        {kind: "workspace", key: project, label: "项目 A", path: "C:\\research\\项目 A", ...totals(22)},
        {kind: "workspace", key: "unattributed", label: "未记录项目归属", path: null, ...totals(2)}
      ];
      calls = 24;
    } else if (workspace === "unattributed") {
      groups = [{kind: "session", id: null, ...totals(2)}];
      calls = 2;
    } else if (session_id) {
      groups = [];
      calls = 2;
    } else {
      const ids = page ? [21] : Array.from({length: 20}, (_, i) => i + 1);
      groups = ids.map(id => ({kind: "session", id, ...totals(id === 21 ? 2 : 1)}));
      more = !page;
      calls = 22;
    }
    if (hold) {
      hold = false;
      await new Promise(resolve => { release = resolve; });
      throw Error("stale");
    }
    const count = totals(calls, 1);
    return {totals: count, groups, more, models: [{provider: "custom", model: "fixture", ...count}],
      recent_days: [{day: "2026-01-01", ...count}]};
  };
  try {
    await projectDocument();
    window.KagentSettings.open("usage"); await tick();
    const list = get("usage-groups");
    const summary = () => get("token-usage-summary").querySelector("dd")?.textContent;
    check(list.children.length === 2 && summary() === "24", "all workspaces and historical requests");
    list.querySelector("button").click(); await tick();
    check(queries.at(-1).selection.workspace === project && summary() === "22", "project scope");
    check(list.children.length === 20 && get("usage-prev").disabled && !get("usage-next").disabled, "first session page");
    get("usage-next").click(); await tick();
    check(queries.at(-1).selection.page === 1 && list.children.length === 1 && get("usage-next").disabled, "last session page");
    list.querySelector("button").click(); await tick();
    check(queries.at(-1).selection.session_id === 21 && summary() === "2", "one session totals");
    check(list.textContent.includes("1 次来自浏览器配对问答") && get("token-usage-models").textContent.includes("fixture"), "origin and model details");
    get("usage-breadcrumb").querySelectorAll("button")[1].click(); await tick();
    check(queries.at(-1).selection.page === 1, "return to same session page");
    list.querySelector("button").click(); await tick();
    const period = get("token-usage-period");
    hold = true;
    period.value = "month"; period.dispatchEvent(new Event("change"));
    period.value = "all"; period.dispatchEvent(new Event("change")); await tick();
    release(); await tick();
    check(queries.at(-1).selection.session_id === 21 && queries.at(-1).period === "all" && summary() === "2" &&
      get("token-usage-status").dataset.error !== "true", "period scope and out-of-order rejection");
    get("usage-breadcrumb").querySelector("button").click(); await tick();
    list.querySelectorAll("button")[1].click(); await tick();
    check(list.textContent.includes("未记录会话归属") && !list.querySelector("button"), "legacy ledger preserves unknown sessions");
    await fetch("/report", {method: "POST", body: "ok"});
  } catch (error) {
    await fetch("/report", {method: "POST", body: String(error?.stack || error)});
  } finally {
    window.__TAURI__.core.invoke = previous;
  }
};
