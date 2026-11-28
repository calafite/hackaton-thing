import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// /api proxies to the Rust solver-api so dev avoids CORS entirely;
// production deploys should point VITE_API_BASE at the solver origin.
export default defineConfig({
  plugins: [react()],
  optimizeDeps: {
    exclude: ["maplibre-gl"],
  },
  server: {
    proxy: {
      "/api": {
        target: "http://localhost:8080",
        changeOrigin: true,
        rewrite: (p) => p.replace(/^\/api/, ""),
      },
    },
  },
});
