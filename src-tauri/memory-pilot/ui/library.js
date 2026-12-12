// Every view belongs to the most recent native lease and request.
export function bindLibrary(doc, invoke) {
  const el = id => doc.getElementById(id);
  const panel = el("library");
  const output = el("libraryRecords");
  const status = el("libraryNotice");
  let lease, generation = 0;
  function reset() {
    generation++; lease = undefined; panel.hidden = true; panel.disabled = true;
    output.replaceChildren(); status.textContent = ""; el("libFile").replaceChildren();
    el("libQuery").value = ""; el("libRevision").value = "0";
  }
  async function call(command, args, render) {
    if (!lease) return;
    const ticket = ++generation;
    try {
      const result = await invoke(command, {...args,lease});
      if (lease && ticket === generation) return render(result);
    } catch (error) {
      if (ticket === generation) { output.replaceChildren(); status.textContent = String(error); }
    }
  }
  function add(parent, tag, text) {
    const child = doc.createElement(tag); child.textContent = text; parent.append(child); return child;
  }
  function button(parent, label, handler) { const b = add(parent,"button",label); b.type="button"; b.onclick=handler; }
  function start(label) { output.replaceChildren(); status.textContent=label; }
  function list() {
    return call("library_list",{}, v=>{
      start(v.owner+" · "+v.room+" · "+JSON.stringify(v.scope)+" · "+v.bytes+" source bytes");
      for(const d of v.documents) {
        const row=add(output,"section",d.name+" · revision "+d.revision+" · "+d.status+" · "+d.chunks+" chunks");
        if(d.status==="indexed") button(row,"Inspect document",()=>detail(d.id,Number(d.revision)));
        for(const action of d.status==="indexed"?["reindex","archive","delete"]:["delete"])
          button(row,action,()=>call("library_change",{id:d.id,revision:Number(d.revision),action},list));
      }
    });
  }
  function mutate(action, after) { return call("graph_change",{action},after); }
  function cite(parent,c) {
    add(parent,"p",c.name+" · r"+c.revision+" · "+(c.page?"page "+c.page:c.section||"text")+" · bytes "+c.start+"–"+c.end+" · "+c.hash);
    button(parent,"Open source",()=>detail(c.document,c.revision));
  }
  function detail(id,revision) {
    return call("library_detail",{id,revision},d=>{
      start(d.name+" · revision "+revision); el("libRevision").value=String(revision);
      for(const c of d.chunks) { cite(output,c); add(output,"pre",c.text); }
      for(const [ref,nodeId,label,kind,state,rev] of d.candidates) {
        const row=add(output,"section",label+" · "+kind+" · "+state+" source");
        if(state==="pending") for(const accept of [true,false]) button(row,accept?"Review source":"Reject source",()=>mutate({op:"review-source",id:ref,revision:Number(rev),accept},()=>detail(id,revision)));
        else button(row,"Inspect node",()=>node(nodeId));
      }
      button(output,"Extract relationship proposals",()=>mutate({op:"from-document",id,revision},graphSearch));
    });
  }
  function graphSearch() {
    return call("graph_search",{query:el("libQuery").value,kind:el("libKind").value||null},rows=>{
      start(rows.length+" matching nodes in this room");
      for(const [id,label,kind,sense] of rows) button(output,label+" · "+kind+" · "+sense,()=>node(id));
    });
  }
  function node(id) {
    return call("graph_node",{id},n=>{
      start(n.label+" · "+n.kind+" · "+n.verification);
      for(const s of n.sources) { if(s.document) cite(output,s); else add(output,"p",s.event+" · memory "+s.memory+" · "+s.hash); }
      button(output,"Expand neighbors",()=>call("graph_walk",{id,limits:{depth:Number(el("libDepth").value)},relation:el("libRelation").value||null},v=>{
        start(v.edges.length+" reviewed relationships");
        for(const vNode of v.nodes) button(output,vNode.label+" · "+vNode.kind,()=>node(vNode.id));
        for(const e of v.edges) add(output,"p",e.src+" → "+e.relation+" → "+e.dst);
      }));
      for(const [edge,src,dst,kind,state,revision,chunk,proposal] of n.edges.filter(e=>!el("libRelation").value||e[3]===el("libRelation").value)) {
        const row=add(output,"section",kind+" · "+state+" · evidence "+(chunk||proposal));
        button(row,"Other endpoint",()=>node(src===id?dst:src));
        if(state==="pending") for(const accept of [true,false]) button(row,accept?"Approve relationship":"Reject relationship",()=>mutate({op:"review-edge",id:edge,revision:Number(revision),accept},()=>node(id)));
        button(row,"Delete relationship",()=>mutate({op:"delete-edge",id:edge,revision:Number(revision)},()=>node(id)));
      }
      for (const alias of new Set(n.sources.map(s=>s.alias).filter(alias=>alias && alias!==n.label))) {
        button(output,"Use source label "+alias,()=>mutate({op:"relabel",id,revision:n.revision,label:alias},()=>node(id)));
      }
      button(output,"Delete node",()=>mutate({op:"delete-node",id,revision:n.revision},graphSearch));
    });
  }
  el("libList").onclick=list;
  el("libImport").onclick=()=>call("library_import",{file:el("libFile").value,expected:Number(el("libRevision").value),size:512,overlap:0},list);
  el("libDocuments").onclick=()=>call("library_search",{query:el("libQuery").value},rows=>{
    start(rows.length+" cited chunks"); for(const c of rows){cite(output,c);add(output,"p",c.text);}
  });
  el("libGraph").onclick=graphSearch;
  el("libPreview").onclick=()=>call("library_preview",{query:el("libQuery").value,expand:true,limits:{budget:Number(el("budget").value)}},v=>{
    start(v.destination+" · "+v.estimated_tokens+" estimated tokens"); for(const e of v.untrusted_evidence)add(output,"p",JSON.stringify(e));
  });
  return {reset, enabled:()=>Boolean(lease), propose:id=>mutate({op:"dream",proposal:id},()=>{start("Relationship submitted for graph review.");}),
    open(grant) {
      reset(); lease=grant;panel.hidden=false;panel.disabled=false;
      return call("library_files",{},names=>{for(const name of names)add(el("libFile"),"option",name);return list();});
    }
  };
}
