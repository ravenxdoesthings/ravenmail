import { defineConfig } from "vite";
import { sveltekit } from "@sveltejs/kit/vite";

// Dev server proxies API calls to the Rust backend.
export default defineConfig({
  plugins: [sveltekit()],
  server: {
    port: 5173,
    proxy: { "/api": "http://127.0.0.1:8080" },
  },
});
