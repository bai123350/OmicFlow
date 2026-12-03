module.exports = async function generalNoticePreferences() {
  const original = window.__TAURI__.core.invoke;
  let saved = {completed:false, failed:false}, rejectWrite = false, rejectRead = false;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "get_general_notice_settings") {
      if (rejectRead) throw Error("读取失败");
      return {...saved};
    }
    if (command === "save_general_notice_settings") {
      if (rejectWrite) throw Error("保存失败");
      saved = structuredClone(args.settings);
      return {...saved};
    }
    return original(command, args);
  };
  const check = (value, message) => { if (!value) throw Error(message); };
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  try {
    window.KagentSettings.open("general");
    await tick();
    const panel = document.getElementById("general-notice-controls");
    const completed = panel.querySelector("#notice-completed");
    const failed = panel.querySelector("#notice-failed");
    const fields = panel.querySelector("fieldset");
    const form = panel.querySelector("form");
    const retry = panel.querySelector("#general-notice-retry");
    check(!fields.disabled && !completed.checked && !failed.checked, "quiet defaults");
    completed.checked = true;
    form.requestSubmit();
    await tick();
    check(saved.completed && !saved.failed, "save only completion");
    window.KagentSettings.open("general");
    await tick();
    check(completed.checked && !failed.checked, "load persisted choices");
    rejectWrite = true;
    completed.checked = false;
    failed.checked = true;
    form.requestSubmit();
    await tick();
    check(saved.completed && !saved.failed && !retry.hidden, "failed write preserves previous settings");
    rejectWrite = false;
    retry.click();
    await tick();
    check(completed.checked && !failed.checked, "retry restores saved values");
    completed.checked = false;
    failed.checked = true;
    form.requestSubmit();
    await tick();
    check(!saved.completed && saved.failed, "save only failure");
    rejectRead = true;
    window.KagentSettings.open("general");
    await tick();
    check(fields.disabled && !retry.hidden, "failed read remains recoverable");
    rejectRead = false;
    retry.click();
    await tick();
    check(!fields.disabled && !completed.checked && failed.checked, "failed read recovers");
    await fetch("/report", {method:"POST", body:"ok"});
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
