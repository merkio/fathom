import "@fontsource-variable/inter";
import "@fontsource/jetbrains-mono/400.css";
import "./styles/theme.css";
import "./styles/base.css";
import { createPinia } from "pinia";
import PrimeVue from "primevue/config";
import { createApp } from "vue";
import App from "./App.vue";

import { loadSqlTools } from "./sql/engine";
import { useSession } from "./stores/session";
import wasmUrl from "../../apps/sql-wasm/pkg/sql_wasm_bg.wasm?url";

// Completion, highlighting and the reading of statements are needed before anything is shown.
loadSqlTools(wasmUrl).then(
  () => {
    const app = createApp(App);
    app.use(createPinia());
    app.use(PrimeVue, { unstyled: true });
    app.mount("#app");
    useSession().start();
  },
  (error: unknown) => {
    const root = document.getElementById("app");
    if (root) root.textContent = `Fathom could not start: ${String(error)}`;
  },
);
