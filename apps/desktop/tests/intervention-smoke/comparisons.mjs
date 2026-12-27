import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import fs from "node:fs";
import path from "node:path";

const labels = {verified:"样本集合一致", different:"样本集合不同", declaration_only:"仅有划分声明"};
const observationLabels = {verified:"指标样本与划分一致", different:"指标样本与划分不同"};
const predictionLabels = {verified:"预测与准确率逐样本一致", different:"预测与准确率逐样本不同"};

function expectedMembership(changed) {
  const ids = ["stage6-private-42", changed ? "stage6-private-β" : "stage6-private-α", "stage6-private-猫"];
  const hash = createHash("sha256");
  for (const bytes of ids.map(id => Buffer.from(id, "utf8")).sort(Buffer.compare)) {
    const length = Buffer.alloc(4);
    length.writeUInt32BE(bytes.length);
    hash.update(length).update(bytes);
  }
  return hash.digest("hex");
}

function checkPrivacy(value) {
  const text = Buffer.isBuffer(value) ? value : JSON.stringify(value);
  assert.ok(!text.includes("stage6-private-"), "private sample ID reached the desktop");
  assert.ok(!text.includes("stage8-private-label-"), "private prediction label reached the desktop");
}

const sha256Of = bytes => createHash("sha256").update(bytes).digest("hex");

export async function verifyComparisons(harness) {
  const {project, hosts, nodeDir, file, until, evaluate, chat, click, invoke, dispatches, mode} = harness;
  const split = mode !== "comparison";
  const predictions = mode === "predictions";
  const observations = predictions || mode === "observations";
  const reports = path.join(project, "reports");
  const read = id => invoke("research_plan", {taskId:id});
  const request = goal => "科研计划：" + goal + "；文献：graph neural networks；指标：accuracy；" +
    hosts.map(host => host + " " + nodeDir(host) + "/experiment").join("；");
  for (const host of hosts) fs.writeFileSync(file(host + ".online"), "");

  async function run(goal, expected) {
    const receipt = await chat(request(goal));
    const id = receipt.request_id;
    assert.ok(id);
    const plan = await until(async () => {
      const snapshot = await read(id);
      const branches = snapshot.provenance.filter(s => s.kind === "metrics");
      const terminal = snapshot.steps.every(s => ["failed","blocked","succeeded"].includes(s.state));
      if (!terminal || branches.length !== 2 || !branches.every(s => s.log_status === "complete")) return;
      return snapshot;
    }, goal + ": await remote receipts", 120000);
    assert.equal(plan.comparisons?.length, 1);
    const [comparison] = plan.comparisons;
    assert.equal(comparison.status, expected, comparison.reasons.join(" "));
    const changed = expected === "incompatible";
    const splitChanged = changed && !observations;
    assert.equal(comparison.split_verification, split ? (splitChanged ? "different" : "verified") : "declaration_only");
    const observationChanged = changed && mode === "observations";
    if (observations) assert.equal(comparison.observation_verification, observationChanged ? "different" : "verified");
    if (predictions) assert.equal(comparison.prediction_verification, changed ? "different" : "verified");
    assert.equal(comparison.metric, "accuracy");
    const n = observations ? 3 : 2;
    assert.deepEqual(comparison.rows.map(r => [r.host,r.stats.n,r.stats.mean,r.stats.min,r.stats.max,r.unit]),
      predictions ? hosts.map(host => [host,3,0.666666666667,0,1,"fraction"]) :
        [["smoke-a",n,0.8,0.7,0.9,"fraction"], ["smoke-b",n,0.9,0.8,1,"fraction"]]);
    const sourceDigests = harness.sourceDigests();
    for (const row of comparison.rows) {
      assert.deepEqual([row.metrics_sha256, row.manifest_sha256], sourceDigests[row.host].slice(0,2));
      if (split) {
        assert.equal(row.sample_count, 3);
        assert.equal(row.split_file_sha256, sourceDigests[row.host][2]);
        assert.equal(row.membership_sha256, expectedMembership(splitChanged && row.host === "smoke-b"));
      }
      if (observations) {
        assert.equal(row.observed_sample_count, n);
        assert.equal(row.observed_membership_sha256, expectedMembership(observationChanged && row.host === "smoke-b"));
      }
      if (predictions) {
        assert.equal(row.predictions_file_sha256, sourceDigests[row.host][3]);
        assert.equal(row.prediction_checked_count, 3);
        assert.equal(row.prediction_mismatch_count, changed && row.host === "smoke-b" ? 2 : 0);
      }
    }
    assert.notEqual(comparison.rows[0].metrics_sha256, comparison.rows[1].metrics_sha256);
    if(predictions&&!changed){
      const packet={taskId:id,projectPath:project,sessionId:await evaluate("window.KagentChat.sessionId"),
        request:{host:hosts[0],roots:hosts.map(h=>nodeDir(h)+"/experiment"),
          ordinals:comparison.rows.map(r=>r.ordinal),hashes:comparison.rows.map(r=>r.predictions_file_sha256),
          independent:true,authorized:false,labels:["stage8-private-label-猫","stage8-private-label-犬"]}};
      await assert.rejects(invoke("research_paired_predictions",packet));
      packet.request.authorized=true;
      const paired=await invoke("research_paired_predictions",packet);
      checkPrivacy(paired);
      assert.deepEqual(paired.counts,[2,0,0,1]);
      assert.deepEqual(paired.bounds,[0,0]);
      assert.equal(paired.coverage,3);
      console.log("Packaged paired prediction verifier passed on the shared WSL fixture");
    }
    if (split) {
      assert.notEqual(comparison.rows[0].split_file_sha256, comparison.rows[1].split_file_sha256);
      checkPrivacy(plan);
      const turn = await chat("任务结果 " + id);
      checkPrivacy(turn);
      for (const value of [labels[comparison.split_verification], ...comparison.rows.map(row => row.membership_sha256)]) {
        assert.ok(turn.answer.includes(value), "missing sample verification in chat: " + value);
      }
      if (observations) {
        for (const value of [observationLabels[comparison.observation_verification], ...comparison.rows.map(row => row.observed_membership_sha256)]) {
          assert.ok(turn.answer.includes(value), "missing observed membership in chat: " + value);
        }
      }
      if (predictions) {
        assert.ok(turn.answer.includes(predictionLabels[comparison.prediction_verification]));
        for (const row of comparison.rows) assert.ok(turn.answer.includes(row.predictions_file_sha256));
      }
    }
    return plan;
  }

  async function exportFromPanel(plan, screenshotName) {
    const id = plan.task_id;
    const status = plan.comparisons[0].status;
    await evaluate("window.OmicFlowTasks.open(" + JSON.stringify(id) + ",true)");
    const selector = '#plan-comparison [data-metric="accuracy"][data-status="' + status + '"]';
    await until(() => evaluate("!!document.querySelector(" + JSON.stringify(selector) + ")"), "comparison visible");
    const verification = plan.comparisons[0].split_verification;
    const badge = selector + ' .comparison-split[data-verification="' + verification + '"]';
    assert.equal(await evaluate("document.querySelector(" + JSON.stringify(badge) + ")?.innerText"), labels[verification]);
    const observation = plan.comparisons[0].observation_verification;
    if (observations) {
      const badge = selector + ' .comparison-observations[data-verification="' + observation + '"]';
      assert.equal(await evaluate("document.querySelector(" + JSON.stringify(badge) + ")?.innerText"), observationLabels[observation]);
    }
    const prediction = plan.comparisons[0].prediction_verification;
    if (predictions) {
      const badge = selector + ' .comparison-predictions[data-verification="' + prediction + '"]';
      assert.equal(await evaluate("document.querySelector(" + JSON.stringify(badge) + ")?.innerText"), predictionLabels[prediction]);
    }
    await click("#plan-export");
    const [savedPath, evidencePath] = await until(async () => {
      const note = await evaluate("document.querySelector('#plan-export-result').innerText");
      const lines = note.split(/\r?\n/);
      const report = lines.find(line => line.startsWith("报告已保存 · "));
      const evidence = lines.find(line => line.startsWith("离线证据包 · "));
      if (report && evidence) return [report.slice("报告已保存 · ".length), evidence.slice("离线证据包 · ".length)];
    }, "UI report export");
    assert.equal(path.dirname(savedPath), reports);
    assert.equal(path.extname(savedPath), ".md");
    assert.equal(path.dirname(evidencePath), reports);
    const bytes = fs.readFileSync(savedPath);
    const sha256 = sha256Of(bytes);
    const evidenceBytes = fs.readFileSync(evidencePath);
    const evidenceSha256 = sha256Of(evidenceBytes);
    assert.equal(path.basename(evidencePath), `evidence-${evidenceSha256}.html`);
    const replay = await invoke("export_research_report", {taskId:id, projectPath:project});
    assert.deepEqual([replay.path,replay.sha256,replay.evidence_path], [savedPath,sha256,evidencePath]);
    const content = bytes.toString("utf8");
    const html = evidenceBytes.toString("utf8");
    assert.ok(content.includes(`](./${path.basename(evidencePath)})`), "Markdown links to its verified evidence file");
    assert.ok(html.includes(id) && html.includes('id="file-check"'), "offline viewer contains this task's file checker");
    checkPrivacy(html);
    assert.ok(content.includes(id));
    for (const row of plan.comparisons[0].rows) {
      const files = [["metrics.csv",row.metrics_sha256], ["experiment.json",row.manifest_sha256]];
      if (split) files.push(["split.csv",row.split_file_sha256]);
      if (predictions) files.push(["predictions.csv",row.predictions_file_sha256]);
      for (const [name, digest] of files) {
        assert.ok(html.includes(`<option value="${digest}">${row.host} · ${row.workdir}/${name} · 操作 ${row.operation}</option>`),
          `offline file checker binds ${row.host}'s ${name} to the corresponding operation and captured digest`);
      }
      const numericRow = [row.ordinal, row.host, row.stats.n, row.stats.mean, row.stats.min, row.stats.max, row.unit];
      assert.ok(content.includes("| " + numericRow.join(" | ") + " |"), "missing numeric report row");
      const sources = [row.operation,row.workdir,row.metrics_sha256,row.manifest_sha256,row.split];
      if (split) sources.push(row.split_file_sha256, row.membership_sha256, "划分样本数 · " + row.sample_count);
      if (observations) sources.push("指标样本集合 SHA-256 · " + row.observed_membership_sha256, "指标样本数 · " + row.observed_sample_count);
      if (predictions) sources.push("predictions.csv SHA-256 · " + row.predictions_file_sha256,
        "预测核对数 · " + row.prediction_checked_count, "预测不符数 · " + row.prediction_mismatch_count);
      for (const source of sources) {
        assert.ok(source && content.includes(source), "missing report source " + source);
      }
    }
    assert.ok(content.includes(status === "comparable" ? "口径一致" : "口径不一致"));
    if (split) {
      assert.ok(content.includes(labels[verification]));
      checkPrivacy(content);
    }
    if (observations) assert.ok(content.includes(observationLabels[observation]));
    if (predictions) assert.ok(content.includes(predictionLabels[prediction]));
    if (screenshotName) {
      await evaluate("document.querySelector('#plan-comparison').scrollIntoView({block:'center'})");
      fs.writeFileSync(file(screenshotName),Buffer.from(await harness.screenshot(),"base64"));
    }
    await click("#task-history-close");
    return {path:savedPath,sha256,evidence_path:evidencePath,evidence_sha256:evidenceSha256};
  }

  function assertChatDelivery(turn, taskId, report) {
    assert.equal(turn.action, "job_report");
    for (const value of [taskId, report.path, report.sha256, report.evidence_path]) {
      assert.ok(turn.answer.includes(value), "chat delivery is missing " + value);
    }
  }

  const latest = "导出研究报告";
  const matched = await run("比较测试集口径", "comparable");
  const latestTurn = await chat(latest);
  assert.deepEqual(fs.readdirSync(reports).map(name => path.extname(name)).sort(), [".html",".md"],
    "chat saves both report and offline evidence before the panel opens");
  const first = await exportFromPanel(matched, "matched.png");
  assertChatDelivery(latestTurn, matched.task_id, first);
  // Keep a native request with a known ID, as if the frontend lost its acknowledgement.
  const retry = {question:latest, projectPath:project, requestId:crypto.randomUUID()};
  const original = await invoke("chat_send", retry);
  assertChatDelivery(original, matched.task_id, first);
  harness.changeFixture();
  assert.deepEqual((await read(matched.task_id)).comparisons, matched.comparisons);
  const secondGoal = {observations:"复核节点 B 指标实际使用的样本", predictions:"复核节点 B 更新后的逐样本预测"};
  const mismatch = await run(secondGoal[mode] ?? "复核节点 B 更新的划分", "incompatible");
  const second = await exportFromPanel(mismatch, observations ? "different-" + mode + ".png" : "different-split.png");
  if (observations) {
    const before = matched.comparisons[0].rows;
    const after = mismatch.comparisons[0].rows;
    assert.deepEqual(after.map(row => row.split_file_sha256), before.map(row => row.split_file_sha256));
    assert.equal(after[0].metrics_sha256, before[0].metrics_sha256);
    if (predictions) {
      assert.equal(after[1].metrics_sha256, before[1].metrics_sha256);
      assert.equal(after[0].predictions_file_sha256, before[0].predictions_file_sha256);
      assert.notEqual(after[1].predictions_file_sha256, before[1].predictions_file_sha256);
    } else {
      assert.notEqual(after[1].metrics_sha256, before[1].metrics_sha256);
    }
    assert.deepEqual(after.map(row => row.stats), before.map(row => row.stats));
  }
  assert.notEqual(first.path, second.path);
  assert.notEqual(first.evidence_path, second.evidence_path);
  assert.equal(sha256Of(fs.readFileSync(first.path)), first.sha256, "the earlier Markdown is still intact");
  assert.equal(sha256Of(fs.readFileSync(first.evidence_path)), first.evidence_sha256, "the earlier offline evidence is still intact");
  const newestTurn = await chat(latest);
  assertChatDelivery(newestTurn, mismatch.task_id, second);
  const explicitTurn = await chat(latest + " " + matched.task_id);
  assertChatDelivery(explicitTurn, matched.task_id, first);
  assert.deepEqual(mismatch.comparisons[0].rows.map(r => r.split), ["held-out test",split ? "held-out test" : "validation"]);
  assert.deepEqual(matched.comparisons[0].rows.map(r => r.split), ["held-out test","held-out test"]);
  await harness.restart();
  const historyBeforeReplay = await invoke("chat_history");
  assert.deepEqual(await invoke("chat_send", retry), original);
  assert.deepEqual(await invoke("chat_history"), historyBeforeReplay, "retry must not duplicate a chat turn");
  assert.deepEqual((await read(matched.task_id)).comparisons, matched.comparisons);
  assert.deepEqual((await read(mismatch.task_id)).comparisons, mismatch.comparisons);
  assert.deepEqual(await exportFromPanel(matched),first);
  assert.deepEqual(await exportFromPanel(mismatch),second);
  checkPrivacy(historyBeforeReplay);
  if (predictions) checkPrivacy(fs.readFileSync(file("conversation.sqlite3")));
  const expectedFiles = [first,second].flatMap(report => [path.basename(report.path),path.basename(report.evidence_path)]);
  assert.deepEqual(fs.readdirSync(reports).sort(), expectedFiles.sort());
  for (let i = 0; i < hosts.length; i++) {
    const ops = [matched,mismatch].map(p => p.comparisons[0].rows[i].operation);
    assert.equal(new Set(ops).size, 2);
    assert.deepEqual(dispatches(hosts[i]),ops);
  }
  const remote = await until(harness.audit, "four tmux receipts and zero open sessions", 12000);
  const record = {
    matched:{id:matched.task_id,comparison:matched.comparisons[0],report:first},
    mismatch:{id:mismatch.task_id,comparison:mismatch.comparisons[0],report:second},
    chatDelivery:{latest:latestTurn.answer, afterNewPlan:newestTurn.answer,
      explicit:explicitTurn.answer, replayedRequest:retry.requestId, turnCount:historyBeforeReplay.length},
    remote,
  };
  const acceptance = file(mode + "-acceptance.json");
  fs.writeFileSync(acceptance, JSON.stringify(record,null,2));
  console.log(JSON.stringify({acceptance,first,second,remote}));
}
