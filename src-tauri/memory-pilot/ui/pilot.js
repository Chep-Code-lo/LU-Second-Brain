"use strict";
const byId=id=>document.getElementById(id);
const value=id=>byId(id).value;
let lease;
function bind(button,action){
  byId(button).addEventListener("click",async()=>{
    try {const result=await action();byId("result").textContent=JSON.stringify(result??"Done",null,2)}
    catch(error){byId("result").textContent=String(error)}
  });
}
const invoke=(name,data={})=>window.__TAURI__.core.invoke(name,{...data,lease});
bind("unlock",async()=>{lease=await invoke("memory_request_access");byId("controls").disabled=false;return "Native approval granted"});
bind("lock",async()=>{await invoke("memory_lock");lease=undefined;byId("controls").disabled=true;return "Locked"});
const entry=()=>({id:value("id"),title:value("title"),content:value("content"),kind:"semantic",evidence:value("evidence")});
const target=()=>({id:value("id"),revision:Number(value("revision"))});
bind("create",()=>invoke("memory_create",{entry:entry()}));
bind("get",()=>invoke("memory_get",{id:value("id")}));
bind("update",()=>invoke("memory_update",{entry:entry(),revision:target().revision}));
bind("review",()=>invoke("memory_review_candidate",{...target(),evidence:value("evidence")}));
bind("delete",()=>invoke("memory_delete",target()));
bind("search",()=>invoke("memory_search",{query:value("message"),limit:15}));
bind("preview",()=>invoke("memory_preview",{message:value("message"),destination:value("destination")}));
