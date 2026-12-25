import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

export default defineConfig({
  base: "/ui/",
  plugins: [react()],
  build: {
    outDir: "dist",
    emptyOutDir: true,
    target: "es2022",
    sourcemap: false,
  },
  server: {
    port: 5173,
    proxy: {
      "/v2": "http://127.0.0.1:18080",
      "/classify": "http://127.0.0.1:18080",
      "/classify-video": "http://127.0.0.1:18080",
      "/classify-many": "http://127.0.0.1:18080",
      "/cleanup-cache": "http://127.0.0.1:18080",
      "/health": "http://127.0.0.1:18080",
      "/openapi.json": "http://127.0.0.1:18080",
    },
  },
});
