// Run from the repo root with Node 22+, rustc, WebView2, WSL/Python 3 and tmux.
// node apps/desktop/tests/intervention-smoke/desktop.mjs path/to/extracted/OmicFlow.exe
import assert from "node:assert/strict";
import {execFileSync, spawn} from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import {fileURLToPath} from "node:url";
import {setTimeout as delay} from "node:timers/promises";
import {verifyComparisons} from "./comparisons.mjs";
import {verifyVariants} from "./variants.mjs";
import pdfEvidence from "../pdf.cjs";

const exe = fs.realpathSync(process.argv[2]);
const args = process.argv.slice(3);
const modes = ["predictions", "observations", "split", "comparison", "variants"];
const mode = modes.find(name => args.includes("--" + name));
const pdfOnly=args.includes("--pdf");
const researchOnly=args.includes("--research");
if(researchOnly&&!pdfOnly) throw Error("Use --pdf --research for the offline WebView2 fixture");
const helpers = pdfOnly ? null : fs.realpathSync(args.find(arg => !modes.some(name => arg === "--" + name)) || path.join(path.dirname(exe), "remote"));
const scripts = path.dirname(fileURLToPath(import.meta.url));
const run = "omicflow-smoke-" + crypto.randomUUID().replaceAll("-", "");
const root = path.resolve("target", run);
const project = path.join(root, "research");
fs.mkdirSync(project, {recursive:true});
const distro = process.env.KAGENT_TEST_WSL_DISTRO || "Ubuntu-22.04";
const wsl = (...args) => execFileSync("wsl.exe", ["-d",distro,"--exec",...args], {encoding:"utf8",windowsHide:true}).trim();
const linux = s => wsl("wslpath","-a",s.replaceAll("\\","/"));
const bridge = pdfOnly ? "" : linux(path.join(scripts,"nodes.py"));
const fixture = pdfOnly ? "" : linux(root);
if (!pdfOnly) {
  execFileSync("rustc",[path.join(scripts,"ssh.rs"),"-o",path.join(root,"ssh.exe")],{windowsHide:true});
  const setup = mode ? "setup-" + mode : "setup";
  wsl("python3","-B",bridge,setup,fixture,linux(helpers));
}
const env = {...process.env,KAGENT_DATA_DIR:root,WEBVIEW2_USER_DATA_FOLDER:path.join(root,"webview"),
  OMICFLOW_SMOKE_FIXTURE:fixture,OMICFLOW_SMOKE_BRIDGE:bridge,KAGENT_TEST_WSL_DISTRO:distro};
const oldPath=env.Path || env.PATH;
for (const key of Object.keys(env)) {
  if (key.toLowerCase() === "path" || key.includes("API_KEY") || /^KAGENT_(CHAT|CUSTOM|OLLAMA)_/.test(key)) delete env[key];
}
env.Path = root + path.delimiter + oldPath;
const hosts = ["smoke-a","smoke-b"];
const nodeDir = host => "/tmp/" + run + "/" + host;
const file = name => path.join(root,name);
function dispatches(host) {
  const log = file(host + ".dispatch");
  return fs.existsSync(log) ? fs.readFileSync(log, "utf8").trim().split(/\r?\n/) : [];
}
let app, socket, rpc;
async function until(check, label, ms=30000) {
  let err;
  for (const end=Date.now()+ms; Date.now()<end;) {
    if (app && app.exitCode !== null) throw Error("Desktop exited: " + app.exitCode);
    try {
      const value = await check();
      if (value) return value;
    } catch (e) {
      err = e;
    }
    await delay(180);
  }
  throw Error(label+" timed out"+(err ? ": "+err : ""));
}
async function evaluate(expression, timeout) {
  const result=await rpc("Runtime.evaluate",{expression,returnByValue:true,awaitPromise:true},timeout);
  if(result.exceptionDetails) throw Error(result.exceptionDetails.exception?.description || result.exceptionDetails.text);
  return result.result.value;
}
const invoke=(name,args={})=>evaluate("window.__TAURI__.core.invoke("+JSON.stringify(name)+","+JSON.stringify(args)+")");
const click=id=>evaluate("document.querySelector("+JSON.stringify(id)+").click()");
async function fill(id,value) {
  await evaluate("(()=>{const el=document.querySelector("+JSON.stringify(id)+");el.value="+JSON.stringify(value)+";el.dispatchEvent(new Event('input',{bubbles:true}));el.dispatchEvent(new Event('change',{bubbles:true}));})()");
}
async function workspace() {
  const probe=http.createServer();
  await new Promise(r=>probe.listen(0,"127.0.0.1",r));
  const port = probe.address().port;
  await new Promise(resolve => probe.close(resolve));
  env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS="--remote-debugging-address=127.0.0.1 --remote-debugging-port="+port;
  if (process.env.GITHUB_ACTIONS) env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS+=" --disable-gpu";
  app=spawn(exe,[],{env,windowsHide:true,stdio:"ignore"});
  const page = await until(async () => {
    const response = await fetch("http://127.0.0.1:" + port + "/json/list", {signal:AbortSignal.timeout(2000)})
      .catch(error => { throw error.cause || error; });
    const targets = await response.json();
    const target = targets.find(target => target.type === "page" && target.url.includes("tauri.localhost"));
    if (!target) throw Error("WebView2 connected but no Tauri page among " + targets.length + " targets");
    return target;
  }, "WebView2", 90000);
  socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = reject;
  });
  let sequence = 0;
  const pending = new Map();
  socket.onmessage = event => {
    const reply = JSON.parse(event.data);
    pending.get(reply.id)?.(reply);
    pending.delete(reply.id);
  };
  rpc = (method, params = {}, timeout = 15000) => new Promise((resolve, reject) => {
    const id = ++sequence;
    const timer = setTimeout(() => {
      pending.delete(id);
      reject(Error("WebView2 did not answer " + method));
    }, timeout);
    pending.set(id, reply => {
      clearTimeout(timer);
      if (reply.error) reject(Error(reply.error.message));
      else resolve(reply.result);
    });
    socket.send(JSON.stringify({id, method, params}));
  });
  await until(()=>evaluate("!!(window.KagentNavigation && window.__TAURI__?.core)"),"workbench");
  await evaluate("window.__TAURI__.core.invoke('project_open',{path:"+JSON.stringify(project)+"}).then(p=>window.KagentNavigation.openWorkspace(p))");
  await until(()=>evaluate("document.body.dataset.view==='workspace' && !document.querySelector('#chat-model-toggle').disabled"),"open project");
}
async function close() {
  socket?.close();
  if (app && app.exitCode === null) {
    const done = new Promise(resolve => app.once("exit",resolve));
    app.kill();
    await done;
  }
  app=null;
}
async function chat(question) {
  const matchingTurns = async () => (await invoke("chat_history")).filter(t => t.user === question);
  const previous = (await matchingTurns()).length;
  await fill("#chat-question",question);
  await until(()=>evaluate("!document.querySelector('#chat-send').disabled"),"composer");
  await click("#chat-send");
  // Clearing the composer acknowledges submission. A repeated export can target
  // a newer plan, so wait for its own persisted response before inspecting it.
  return until(async () => {
    const turns = await matchingTurns();
    return turns.length > previous && turns.at(-1);
  }, "chat receipt");
}
async function verifyIntervention() {
  const request="科研计划：比较实验准确率；文献：graph neural networks；指标：accuracy；"+hosts.map(h=>h+" "+nodeDir(h)+"/experiment").join("；");
  const id=(await chat(request)).request_id;
  assert.ok(id);
  const read=()=>invoke("research_plan",{taskId:id});
  const waitState = state => until(async () => {
    const plan = await read();
    return plan.control.state === state && plan;
  }, state, 90000);
  await chat("暂停任务 "+id);
  const paused=await waitState("paused");
  await chat("补充要求 "+id+" "+paused.control.revision+"：指标：F1");
  const amended=await read();
  assert.deepEqual(amended.decision.required_metrics,["accuracy","F1"]);
  await close();
  await workspace();
  for(const host of hosts) fs.writeFileSync(file(host+".online"),"");
  await delay(6100);
  assert.equal((await read()).control.state,"paused");
  assert.deepEqual(hosts.map(dispatches),[[],[]]);
  const pausedChat=await chat("任务进度 "+id);
  assert.ok(pausedChat.answer.includes("已暂停"));
  await evaluate("window.OmicFlowTasks.open("+JSON.stringify(id)+",true)");
  await until(()=>evaluate("document.querySelector('#plan-resume')?.offsetWidth>0"),"resume button");
  await click("#plan-resume");
  await waitState("active");
  await click("#task-history-close");
  const running=await until(async()=>{
    const plan=await read();
    return plan.steps[1].state==="succeeded" && plan.provenance[2].findings.some(f=>f.excerpt.includes("phase4 controlled observation")) && plan;
  },"two tmux operations and live warning",100000);
  const ops=running.steps.filter(s=>s.kind==="metrics").map(s=>s.operation);
  fs.unlinkSync(file("smoke-b.online"));
  await chat("取消任务 "+id);
  const disconnects=file("smoke-b.cancel-offline");
  await until(()=>fs.existsSync(disconnects) && fs.readFileSync(disconnects,"utf8").trim().split(/\r?\n/).includes(ops[1]),"cancel attempt while node B is offline");
  const offline=await waitState("cancelling");
  assert.equal(offline.steps[2].exit_code,null);
  await close();
  await workspace();
  assert.equal((await read()).control.state,"cancelling");
  assert.ok((await chat("任务溯源 "+id+" 第3步")).answer.includes("phase4 controlled observation"));
  fs.writeFileSync(file("smoke-b.online"),"");
  const cancelled=await waitState("cancelled");
  const final=await until(async()=>{const p=await read();return p.provenance[2].findings.length && p.steps[2].exit_code != null && p;},"final receipt");
  assert.deepEqual(final.steps.filter(s=>s.kind==="metrics").map(s=>s.operation),ops);
  assert.deepEqual(hosts.map(dispatches),ops.map(op=>[op]));
  assert.ok(final.provenance[1].verified && !final.provenance[2].verified && !final.provenance.at(-1).verified);
  assert.match((await chat("任务溯源 "+id+" 第2步")).answer,/F1: n=2, mean=0.7/);
  const remoteReceipts=await until(()=>JSON.parse(wsl("python3","-B",bridge,"audit",fixture)),"tmux exits",12000);
  await evaluate("window.OmicFlowTasks.open("+JSON.stringify(id)+",true)");
  await until(()=>evaluate("document.querySelector('#plan-control-state')?.textContent.includes('已取消')"),"final workbench");
  const shot=await rpc("Page.captureScreenshot",{format:"png"});
  fs.writeFileSync(file("workbench.png"),Buffer.from(shot.data,"base64"));
  const result={task:id,paused:paused.control,amended:amended.control,offline:offline.control,final:cancelled.control,
    operations:ops,starts:hosts.map(dispatches),offlineCancellations:fs.readFileSync(disconnects,"utf8").trim().split(/\r?\n/),
    remoteReceipts,provenance:final.provenance};
  fs.writeFileSync(file("acceptance.json"),JSON.stringify(result,null,2));
  console.log(JSON.stringify({report:file("acceptance.json"),task:id,operations:ops,starts:hosts.map(dispatches),final:final.control.state}));
}

async function verifyRemote() {
  for(const host of hosts) {
    await click("#add");
    await fill("#host", host);
    await fill("#helper", nodeDir(host) + "/remote/kagent_tmux.py");
    await evaluate("document.querySelector('#connect-form').requestSubmit()");
    await until(()=>evaluate("document.querySelector('#connection').hidden"),"register "+host);
  }
  if (mode === "variants") {
    await verifyVariants({project, hosts, nodeDir, file, until, evaluate, chat, click, fill, invoke, dispatches,
      restart: async () => { await close(); await workspace(); }});
  } else if (mode) {
    const changeMode = {comparison:"change-split", split:"change-sample", observations:"change-observation", predictions:"change-predictions"}[mode];
    await verifyComparisons({project, hosts, nodeDir, file, until, evaluate, chat, click, invoke, dispatches, mode,
      changeFixture: () => wsl("python3","-B",bridge,changeMode,fixture),
      sourceDigests: () => JSON.parse(wsl("python3", "-B", bridge, "source-digests", fixture)),
      audit: () => JSON.parse(wsl("python3","-B",bridge,"audit-comparison",fixture)),
      restart: async () => { await close(); await workspace(); },
      screenshot: async () => (await rpc("Page.captureScreenshot",{format:"png"})).data});
  } else {
    await verifyIntervention();
  }
}

async function verifyResearchTools(){
  const ids=["workflow-checkpoints","model-budget","session-fork","split-audit","multiplicity","impact","notebook","quality","methods"];
  assert.deepEqual(await evaluate(JSON.stringify(ids)+".filter(id=>!window.OmicFlowLab.has(id))"),[]);
  const sessionId=await until(()=>evaluate("window.KagentChat.sessionId"),"project session");
  const projectPath=await evaluate("history.state.project.path");
  const scope={projectPath,sessionId};
  const read=(command,action="read")=>invoke(command,{...scope,request:{action}});
  assert.deepEqual((await read("workflow_checkpoints","list")).items,[]);
  assert.deepEqual((await read("fork_session","list")).points,[]);
  assert.deepEqual((await read("research_multiplicity")).families,[]);
  assert.deepEqual((await read("research_quality")).overlap,{});
  assert.deepEqual(await read("method_template","list"),[]);
  assert.deepEqual(await invoke("registered_experiment_runs",scope),[]);
  assert.equal((await read("project_model_budget")).limit,null);
  assert.equal((await invoke("project_model_budget",{projectPath,request:{action:"set",limit:2}})).limit,2);
  assert.equal((await read("project_model_budget")).limit,2);
  await evaluate('window.OmicFlowLab.open("model-budget")');
  await until(()=>evaluate('document.querySelector(\'[data-page="model-budget"] input[name="limit"]\')?.value==="2"'),"project budget");
  await click("#lab-close");
  console.log("Packaged research tools and scoped Tauri commands passed in WebView2");
}

const wslSession=pdfOnly ? null : spawn("wsl.exe",["-d",distro,"--exec","cat"],{windowsHide:true,stdio:["pipe","ignore","ignore"]});
try {
  await workspace();
  await invoke("chat_set_model",{selection:{provider:"local",model:null}});
  if(pdfOnly) {
    await until(()=>evaluate("!document.querySelector('#open-professional').hidden"),"research tools");
    if(researchOnly)await verifyResearchTools();
    assert.equal(await evaluate("("+pdfEvidence.toString()+")(true)",60000),"ok");
    console.log("Packaged PDF and evidence locator passed in WebView2");
  } else {
    await verifyRemote();
  }
} finally {
  wslSession?.stdin.end();
  await close();
}
