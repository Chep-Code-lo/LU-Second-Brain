// The native command decides which room, source and operation are authorized.
export function bindLearning(doc, request, records, notice) {
  const el = id => doc.getElementById(id);
  const form = el("learning");
  const observationFields = {
    problem: "Problem", environment: "Environment", outcome: "Observed outcome",
    approach: "Approach", constraints: "Constraints", applicability: "Applicability",
    unsuccessful: "Unsuccessful approach", limitations: "Known limitations", category: "Error category",
    symptom: "Error message", possible_cause: "Root cause hypothesis", confirmed_cause: "Confirmed cause",
    proposed_fix: "Proposed fix", confirmed_fix: "Confirmed fix", validation: "Validation evidence",
  };
  for (const [key, name] of Object.entries(observationFields)) {
    const label = doc.createElement("label");
    label.textContent = name;
    const input = doc.createElement("input");
    input.id = "observation-" + key;
    input.maxLength = 320;
    label.append(input);
    el("observations").append(label);
  }
  function fields() {
    const kind = el("eventKind").value;
    el("observations").hidden = !["experience","error","solution"].includes(kind);
    el("feedbackFields").hidden = kind !== "feedback";
    el("importFields").hidden = kind !== "imported";
    el("targetFields").hidden = !["feedback","correction"].includes(kind);
  }
  el("eventKind").onchange = fields;
  let last;
  let editing;
  function startNew() {
    editing=undefined;last=undefined;
    el("learnSubmit").textContent="Submit event";
    form.querySelectorAll("input,textarea").forEach(node=>{node.value="";});
    el("eventKind").disabled=false;
    fields();
  }
  function editDraft(event) {
    const v=event.input;
    editing={id:event.id,revision:event.revision};
    el("eventKind").value=v.kind;el("eventKind").disabled=true;
    el("learnTopic").value=v.topic;el("learnText").value=v.statement;
    el("targetId").value=v.target?.id||"";el("targetRev").value=v.target?.revision||"";
    el("feedbackQuery").value=v.query||"";el("evidenceRef").value=v.evidence||"";
    for(const key of Object.keys(observationFields))el("observation-"+key).value=v.observation?.[key]||"";
    el("learnSubmit").textContent="Save revised candidate";
    fields();
  }
  el("learnNew").onclick=startNew;
  function input() {
    const kind = el("eventKind").value;
    const reaction = kind === "feedback" ? el("reaction").value : null;
    const targetId = el("targetId").value.trim();
    return {
      kind, topic: el("learnTopic").value.trim(), statement: el("learnText").value.trim(),
      observation: !el("observations").hidden ? Object.fromEntries(Object.keys(observationFields).map(key => [key, el("observation-"+key).value])) : null,
      evidence: kind === "imported" ? el("evidenceRef").value : null, reaction,
      target: !el("targetFields").hidden && targetId ? {id:targetId,revision:Number(el("targetRev").value)} : null,
      query: ["wrong-retrieval","irrelevant","outdated","useful-retrieval"].includes(reaction) ? el("feedbackQuery").value : null,
    };
  }
  function refresh() { return request("learning_panel",{},render); }
  function action(parent,label,callback) {
    const button = doc.createElement("button");
    button.type="button";button.textContent=label;button.onclick=callback;parent.append(button);
  }
  function line(parent,tag,value) {
    const node=doc.createElement(tag);node.textContent=value;parent.append(node);
  }
  function render(panel) {
    el("learningMode").value=panel.mode;
    notice.textContent = panel.owner+" · "+JSON.stringify(panel.scope)+" · "+panel.mode;
    const filter=el("eventFilter").value;
    for(const event of panel.events) {
      if(filter!=="all" && filter!==event.state && filter!==event.input.kind)continue;
      const section=doc.createElement("section"), ref={id:event.id,revision:event.revision};
      line(section,"h2",event.input.topic);
      line(section,"p",event.input.statement);
      line(section,"p",[event.input.kind,event.state,event.verification,event.knowledge_status,event.input.reaction].filter(Boolean).join(" · "));
      if(event.input.observation)for(const [key,value] of Object.entries(event.input.observation))if(value)line(section,"p",observationFields[key]+" · "+value);
      line(section,"small",[event.source.role,event.source.room,event.source.id,"revision "+event.source.revision,event.source.digest].join(" · "));
      if(event.memory)line(section,"p",event.memory+" · revision "+event.memory_revision);
      if(event.previous)line(section,"p","Predecessor "+event.previous+" · revision "+event.previous_revision);
      line(section,"p","Versions "+JSON.stringify(event.versions)+" · Review "+JSON.stringify(event.audit));
      if(["pending","conflict"].includes(event.state)){
        action(section,"Edit event details",()=>editDraft(event));
        action(section,"Confirm evidence",()=>request("learning_review",{...ref,accept:true},refresh));
        action(section,"Reject candidate",()=>request("learning_review",{...ref,accept:false},refresh));
      }
      if(["pending","conflict","confirmed"].includes(event.state)&&event.knowledge_status!=="superseded"){
        const edit=doc.createElement("textarea");
        edit.value=event.input.statement;edit.setAttribute("aria-label","Edited statement");section.append(edit);
        action(section,"Submit revision",()=> {
          const change=event.state==="confirmed" ? {kind:"correction",topic:event.input.topic,statement:edit.value,target:{id:event.memory,revision:event.memory_revision}} : {...event.input,statement:edit.value};
          return request("learning_amend",{...ref,input:change},refresh);
        });
      }
      if(event.input.kind==="preference"&&["disabled","confirmed"].includes(event.state)) {
        const enabled=event.state==="disabled";
        action(section,enabled?"Enable preference":"Disable preference",()=>request("learning_preference",{...ref,memoryRevision:event.memory_revision,enabled},refresh));
      }
      action(section,"Forget learning record",()=>request("learning_delete",ref,refresh));
      records.append(section);
    }
  }
  el("setLearningMode").onclick=()=>request("learning_settings",{next:el("learningMode").value},refresh);
  el("eventFilter").onchange=refresh;
  el("learningRefresh").onclick=refresh;
  el("learnSubmit").onclick=()=>{
    const draft=input(), serialized=JSON.stringify(draft);
    if(editing)return request("learning_amend",{...editing,input:draft},()=>{startNew();refresh();});
    if(last?.body!==serialized)last={body:serialized,key:crypto.randomUUID()};
    return request("learning_submit",{key:last.key,input:draft},()=>{last=undefined;refresh();});
  };
  fields();
  return {
    reset(){
      startNew();form.hidden=true;form.disabled=true;
      form.querySelectorAll("input,textarea").forEach(node=>{node.value="";});
      el("learningMode").value="off";el("eventFilter").value="all";fields();
    },
    open(){form.hidden=false;form.disabled=false;return refresh();},
  };
}
