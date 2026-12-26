import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vite";
import { compression } from "vite-plugin-compression2";
import { VitePWA } from "vite-plugin-pwa";
import solid from "vite-plugin-solid";

export default defineConfig({
  plugins: [
    tailwindcss(),
    solid(),
    VitePWA({
      strategies: "injectManifest",
      srcDir: "src",
      filename: "sw.ts",
      registerType: "autoUpdate",
      injectRegister: "auto",
      manifest: {
        name: "letcode",
        short_name: "letcode",
        description: "letcode remote agent workspace",
        start_url: "/",
        scope: "/",
        display: "standalone",
        theme_color: "#101510",
        background_color: "#101510",
        icons: [
          {
            src: "/pwa-192x192.png",
            sizes: "192x192",
            type: "image/png"
          },
          {
            src: "/pwa-512x512.png",
            sizes: "512x512",
            type: "image/png"
          },
          {
            src: "/pwa-512x512.png",
            sizes: "512x512",
            type: "image/png",
            purpose: "maskable"
          },
          {
            src: "/icon.svg",
            sizes: "any",
            type: "image/svg+xml"
          }
        ]
      },
      injectManifest: {
        globPatterns: ["**/*.{css,html,ico,png,svg,webmanifest}", "assets/index-*.js"]
      }
    }),
    compression({
      algorithm: "gzip",
      exclude: [/\.(br|gz)$/]
    }),
    compression({
      algorithm: "brotliCompress",
      exclude: [/\.(br|gz)$/]
    })
  ],
  server: {
    proxy: {
      "/v1": {
        target: "http://127.0.0.1:8765",
        changeOrigin: true
      },
      "/w": {
        target: "http://127.0.0.1:8765",
        changeOrigin: true
      }
    }
  },
  build: {
    outDir: "dist",
    emptyOutDir: true
  }
});
