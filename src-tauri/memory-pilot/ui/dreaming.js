export function bindDreaming(doc, invoke, library) {
  const el = id => doc.getElementById(id);
  const box = el("dreaming");
  const output = el("dreamRecords");
  const notice = el("dreamNotice");
  let lease, generation = 0, view = 0, timer, pendingPulse = false, requestKey;
  function reset() {
    generation++; view++; lease = undefined; pendingPulse = false; requestKey = undefined;
    clearInterval(timer); timer = undefined;
    box.hidden = true; box.disabled = true; output.replaceChildren(); notice.textContent = "";
    el("dreamMode").value = "off"; el("dreamTask").value = "summary"; el("dreamMinutes").value = "15";
  }
  function line(parent, tag, text) {
    const node = doc.createElement(tag); node.textContent = text; parent.append(node); return node;
  }
  function button(parent, text, action) {
    const b = line(parent,"button",text); b.type = "button"; b.onclick = action;
  }
  async function call(name,args,apply) {
    if (!lease) return;
    const current = generation;
    try {
      const result = await invoke(name,{...args,lease});
      if (lease && current === generation) return apply?.(result);
    } catch (err) {
      if (current === generation) { output.replaceChildren(); notice.textContent = String(err); }
    }
  }
  async function pulse() {
    if (pendingPulse || !lease) return;
    const current = generation; pendingPulse = true;
    try { await call("dream_pulse",{},refresh); } finally { if (current === generation) pendingPulse = false; }
  }
  function refresh() {
    const ticket = ++view;
    return call("dream_panel",{},p => {
      if (ticket !== view) return;
      output.replaceChildren();
      notice.textContent = p.owner+" · "+p.room+" · "+JSON.stringify(p.scope)+" · "+p.mode;
      el("dreamMode").value = p.mode; el("dreamTask").value = p.task; el("dreamMinutes").value = String(Number(p.interval)/60000);
      clearInterval(timer); timer = undefined;
      if (["idle","scheduled"].includes(p.mode)) timer = setInterval(pulse,5000);
      line(output,"p","Next UTC · "+(p.mode==="scheduled"||p.mode==="idle"?new Date(Number(p.next)).toISOString():"—")+" · Limits "+JSON.stringify(p.budget));
      for (const j of p.jobs) {
        const row = line(output,"section","");
        line(row,"h2",j.task+" · "+j.state);
        line(row,"p",j.reason+" · Attempts "+j.attempt+" · Inputs "+j.processed+" · Proposals "+j.generated+" · Duplicates "+j.duplicates+" · Conflicts "+j.conflicts+" · Accepted "+j.accepted+" · Rejected "+j.rejected);
        line(row,"small","Start "+j.started+" · End "+j.ended+" · Job "+j.id);
        const options = {queued:["pause","cancel"],running:["pause","cancel"],paused:["resume","cancel"],"retry-wait":["retry","cancel"],failed:["retry"],"blocked-authorization":["resume","cancel"]};
        for (const action of options[j.state] || []) button(row,action,()=>call("dream_control",{id:j.id,revision:Number(j.revision),action},()=>["resume","retry"].includes(action)?pulse():refresh()));
      }
      for (const proposal of p.proposals) {
        const row=line(output,"section","");
        line(row,"h2",proposal.kind+" · "+proposal.state); line(row,"p",proposal.reason);
        button(row,"Inspect evidence",()=>call("dream_inspect",{id:proposal.id},v=>{
          if (!row.isConnected) return;
          line(row,"p",v.verification+" · "+v.loss);
          if (v.preview) line(row,"p",v.preview);
          for (const ref of v.evidence) line(row,"p",ref.statement+" · "+ref.event+" / "+ref.revision+" · "+ref.verification+" · "+ref.digest);
        }));
        if(proposal.state==="accepted" && proposal.kind==="relationship" && library?.enabled()) button(row,"Propose graph relationship",()=>library.propose(proposal.id));
        if(proposal.state==="pending") for(const accept of [true,false]) button(row,accept?"Accept proposal":"Reject proposal",()=>call("dream_review",{id:proposal.id,revision:Number(proposal.revision),accept},refresh));
      }
    });
  }
  el("dreamSave").onclick=()=>call("dream_settings",{mode:el("dreamMode").value,task:el("dreamTask").value,interval:Number(el("dreamMinutes").value)*60000},refresh);
  el("dreamOff").onclick=()=>call("dream_settings",{mode:"off",task:el("dreamTask").value,interval:900000},refresh);
  el("dreamRun").onclick=()=>{
    const task=el("dreamTask").value;
    if (requestKey?.task!==task) requestKey={task,key:crypto.randomUUID()};
    return call("dream_enqueue",requestKey,()=>{requestKey=undefined;return pulse();});
  };
  el("dreamRefresh").onclick=refresh;
  return {reset,open(grant){reset();lease=grant;box.hidden=false;box.disabled=false;return refresh();}};
}
