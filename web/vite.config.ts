import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [svelte()],
  build: { cssTarget: ["chrome123", "edge123", "firefox120", "safari17.5"] },
  server: {
    fs: { allow: [".", "../words"] },
    proxy: { "/ws": { target: "http://127.0.0.1:4100", ws: true, changeOrigin: true, rewriteWsOrigin: true } },
  },
});
