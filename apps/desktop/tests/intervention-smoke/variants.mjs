import assert from "node:assert/strict";
import fs from "node:fs";

// Exercise persisted lineage through the desktop commands and the real tmux worker.
export async function verifyVariants({project, hosts, nodeDir, file, until, evaluate, chat, click, fill, invoke, dispatches, restart}) {
  for (const host of hosts) fs.writeFileSync(file(host + ".online"), "");
  const sessionId = await until(() => evaluate("window.KagentChat?.sessionId"), "active session");
  const scope = {projectPath:project, sessionId};
  const family = taskId => invoke("research_experiment_family", {...scope, taskId});
  const plan = taskId => invoke("research_plan", {taskId});
  const goal = "科研计划：比较两组图分类准确率；文献：graph classification；指标：accuracy；" +
    hosts.map(host => host + " " + nodeDir(host) + "/experiment").join("；");
  const base = (await chat(goal)).request_id;
  await until(async () => (await family(base))?.can_derive, "completed baseline", 120000);
  const original = await plan(base);
  const metrics = original.steps.filter(s => s.kind === "metrics");
  assert.equal(metrics.length, hosts.length);
  function prepareChanges(directory, value) {
    return {variable:"seed", baseline_value:"42", variant_value:value,
      reason:"核对同一划分不同随机种子的准确率",
      targets:metrics.map(s => ({ordinal:s.ordinal, workdir:nodeDir(s.host) + "/" + directory}))};
  }
  const changes = prepareChanges("variant", "7");
  await evaluate("window.OmicFlowTasks.open(" + JSON.stringify(base) + ",true)");
  await until(() => evaluate("!document.querySelector('#plan-variant-create').hidden"), "variant form");
  await click("#plan-variant-create summary");
  await fill("#variant-variable", changes.variable);
  await fill("#variant-baseline", changes.baseline_value);
  await fill("#variant-value", changes.variant_value);
  await fill("#variant-reason", changes.reason);
  for (const target of changes.targets) await fill(`#variant-directories input[data-ordinal="${target.ordinal}"]`, target.workdir);
  await click("#variant-submit");
  const good = await until(async () => (await family(base))?.children[0]?.child_id, "submitted variant");
  assert.equal(await invoke("derive_research_experiment", {...scope, parentId:base, requestId:good, changes}), good);
  const failed = crypto.randomUUID();
  assert.equal(await invoke("derive_research_experiment", {...scope, parentId:base, requestId:failed,
    changes:prepareChanges("failed", "8")}), failed);
  const result = await until(async () => {
    const snapshot = await family(good);
    return snapshot?.can_derive && snapshot;
  }, "verified seed variant", 120000);
  assert.equal(result.parent.parent_id, base);
  assert.equal(result.parent.changes.reason, "核对同一划分不同随机种子的准确率");
  assert.equal(result.comparisons.length, hosts.length);
  for (const row of result.comparisons) {
    assert.equal(row.change_check.status, "matched");
    const accuracy = row.results.find(r => r.metric === "accuracy");
    assert.ok(accuracy, "recorded accuracy comparison");
    assert.equal(accuracy.status, "comparable", accuracy.reasons.join(" "));
    const [baseline, variant] = accuracy.rows;
    assert.notEqual(baseline.operation, variant.operation);
    assert.equal(baseline.stats.mean, row.host === hosts[0] ? 0.8 : 0.9);
    assert.equal(variant.stats.mean, 0.75);
  }
  const failure = await until(async () => {
    const snapshot = await family(failed);
    return snapshot?.parent?.state === "failed" && snapshot;
  }, "failed variant receipt", 120000);
  assert.match(failure.parent.failure, /没有可汇总的数值列/);
  assert.equal(failure.can_derive, false);
  assert.equal(failure.comparisons.find(row => row.host === hosts[0]).variant_state, "succeeded");
  assert.ok(failure.comparisons.find(row => row.host === hosts[1]).variant_failure);
  const siblings = (await family(base)).children;
  assert.deepEqual(siblings.map(c => c.child_id).sort(), [good,failed].sort());
  assert.match(siblings.find(c => c.child_id === failed).failure, /没有可汇总的数值列/);
  const report = await invoke("export_research_report", {...scope, taskId:good});
  for (const path of [report.path, report.evidence_path]) {
    const text = fs.readFileSync(path, "utf8");
    for (const fact of [base, good, "seed", result.parent.changes.reason, "0.75"]) assert.ok(text.includes(fact), fact);
  }
  await restart();
  assert.deepEqual(await family(good), result);
  assert.deepEqual(await family(failed), failure);
  assert.deepEqual((await plan(base)).comparisons, original.comparisons);
  for (const host of hosts) {
    const ops = dispatches(host);
    assert.equal(ops.length, 3);
    assert.equal(new Set(ops).size, 3);
  }
  const record = {base,good,failed,result,failure,report};
  fs.writeFileSync(file("variants-acceptance.json"), JSON.stringify(record,null,2));
  console.log(JSON.stringify({acceptance:file("variants-acceptance.json"),base,good,failed}));
}
