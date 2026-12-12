import { bindInspector } from "./inspector.js";
bindInspector(document,(name,args)=>window.__TAURI__.core.invoke(name,args));
