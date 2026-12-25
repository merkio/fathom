import vue from "@vitejs/plugin-vue";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

const path = (p: string) => fileURLToPath(new URL(p, import.meta.url));
// `pnpm dev` serves the pages and passes the WebSocket on to a running fathom-server.
const server = process.env.FATHOM_DEV_SERVER ?? "http://127.0.0.1:8787";

export default defineConfig({
  plugins: [vue()],
  resolve: {
    alias: {
      "@": path("./src"),
      "@protocol": path("../backends/protocol/typescript/protocol.ts"),
      "@sql-wasm": path("../apps/sql-wasm/pkg/sql_wasm.js"),
      "@fixtures": path("../backends/protocol/fixtures"),
    },
  },
  build: {
    target: "es2023",
    // Nothing is inlined as a data: URL, so that everything is an ordinary cacheable file.
    assetsInlineLimit: 0,
    chunkSizeWarningLimit: 900,
  },
  server: {
    fs: { allow: [path("..")] },
    proxy: { "/ws": { target: server, ws: true } },
  },
  test: {
    include: ["tests/**/*.test.ts"],
    environment: "node",
  },
});
