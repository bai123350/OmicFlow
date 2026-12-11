module.exports = async function checkFleetRemoval() {
  const check = (condition, message) => { if (!condition) throw Error(message); };
  const tick = () => new Promise(resolve => setTimeout(resolve, 0));
  const alias = "remove-fixture";
  const helper = "remote/probe.py";
  const stored = () => JSON.parse(sessionStorage.getItem("fixture.fleet") || "[]").find(row => row.host === alias);
  const panel = () => document.querySelector(`.host-panel[aria-label="${alias}"]`);
  const fleet = window.KagentFleet;
  const writes = [];
  const original = window.__TAURI__.core.invoke;
  window.__TAURI__.core.invoke = async (command, args) => {
    if (command === "update_fleet_host" && args.helper === null) {
      await new Promise((resolve, reject) => writes.push({args, resolve, reject}));
    }
    return original(command, args);
  };
  try {
    await projectDocument();
    window.KagentNavigation.openWorkspace({name:"A", path:"C:\\Research\\Fleet"});
    const restored = sessionStorage.getItem("fixture.replacementGeneration");
    if (restored) {
      check(panel(), "the replacement registration is restored");
      const remove = fleet.removeHost(alias);
      await tick();
      check(writes[0]?.args.expectedGeneration === restored, "removal after reload uses the persisted registration identity");
      writes[0].resolve();
      check(!await remove && !panel() && !stored(), "the restored registration can be removed");
      await fetch("/report", {method:"POST", body:"ok"});
      return;
    }

    check(!await fleet.connectHost(alias, helper), "register the original host");
    const first = stored().generation;
    const button = panel().querySelector(".remove");
    button.click();
    button.click();
    const pending = fleet.removeHost(alias);
    await tick();
    check(writes.length === 1, "repeated removals share one native write");
    check(writes[0].args.expectedGeneration === first, "removal uses the identity returned by registration");
    writes[0].reject("database busy");
    check(await pending === "database busy" && panel() && stored()?.generation === first,
      "a failed write keeps the panel and registration for a retry");

    const retry = fleet.removeHost(alias);
    await tick();
    check(writes.length === 2, "retry sends a new removal");
    // A second desktop replaces the same alias and helper before this write acquires the database.
    await original("update_fleet_host", {host:alias, helper:null, expectedGeneration:first});
    const replacement = await original("update_fleet_host", {host:alias, helper});
    writes[1].resolve();
    check(await retry && stored()?.generation === replacement && panel(), "the late removal preserves the replacement");
    sessionStorage.setItem("fixture.replacementGeneration", replacement);
    location.reload();
  } catch (error) {
    await fetch("/report", {method:"POST", body:String(error.stack || error)});
  }
};
