import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import path from "node:path";

function isAppSource(source: string) {
  return /^(?:src|packages)\//.test(source) && !source.split("/").includes("node_modules");
}

// https://vitejs.dev/config/
export default defineConfig(() => ({
  base: "./",
  plugins: [
    react(),
    tailwindcss(),
    {
      name: "performance-source-maps",
      apply: "build",
      generateBundle(_, bundle) {
        // The native recorder maps app frames and keeps bundle positions for vendors.
        for (const [file, asset] of Object.entries(bundle)) {
          if (asset.type !== "asset" || !file.endsWith(".js.map") || typeof asset.source !== "string") continue;
          const { sources } = JSON.parse(asset.source) as { sources: string[] };
          if (!sources.some(isAppSource)) {
            delete bundle[file];
          }
        }
      },
    },
    // TEMP DEBUG: beacon endpoint for composer trigger diagnosis. Remove after.
    {
      name: "dbg-beacon",
      configureServer(server) {
        server.middlewares.use("/__dbg", (req, res) => {
          void import("node:fs").then((fs) =>
            fs.appendFileSync("/tmp/composer-dbg.log", new Date().toISOString() + " " + (req.url ?? "") + "\n"),
          );
          res.statusCode = 204;
          res.end();
        });
      },
    },
  ],
  resolve: {
    alias: {
      // Same React runtime exports, without OpenUI's automatic remote devtools loader.
      "@openuidev/react-lang": path.resolve(__dirname, "./node_modules/@openuidev/react-lang/dist/index.native.mjs"),
      "@": path.resolve(__dirname, "./src"),
    },
  },
  clearScreen: false,
  build: {
    // Map sampled bundle positions back to the matching app source revision.
    sourcemap: "hidden",
    rollupOptions: {
      output: {
        sourcemapExcludeSources: true,
        sourcemapPathTransform(source, mapPath) {
          const absoluteSource = path.resolve(path.dirname(mapPath), source);
          const relativeSource = path.relative(__dirname, absoluteSource).replaceAll("\\", "/");
          // External build output and self-update snapshots use different directories.
          return isAppSource(relativeSource) ? relativeSource : "(dependency)";
        },
      },
    },
  },
  server: {
    port: 1420,
    strictPort: true,
    fs: {
      // Sibling plugin repos (e.g. ../ccgui-plugin/usage-stats) are served in
      // dev so external plugins can be exercised without installing.
      allow: [".."],
    },
    watch: {
      ignored: ["**/src-tauri/**", "**/artifacts/**", "**/.artifacts/**"],
    },
  },
}));
