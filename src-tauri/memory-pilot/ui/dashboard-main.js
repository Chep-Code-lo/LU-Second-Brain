import { bindDashboard } from "./dashboard.js";
const app = bindDashboard(document, (command, args) => window.__TAURI__.core.invoke(command, args));
window.addEventListener("pagehide", () => void app.dispose(), {
  once: true
});
