import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

const wasmStubPath = fileURLToPath(new URL("./src/wasmStub.ts", import.meta.url));
const VIRTUAL_WASM_URL_ID = "\0virtual:wasm-stub-url";

function androidWasmStubPlugin(): Plugin {
  return {
    name: "android-wasm-stub",
    enforce: "pre",
    resolveId(source) {
      if (source.endsWith("crossagents_link_wasm.js")) {
        return wasmStubPath;
      }
      if (source.endsWith("crossagents_link_wasm_bg.wasm?url")) {
        return VIRTUAL_WASM_URL_ID;
      }
      return null;
    },
    load(id) {
      if (id === VIRTUAL_WASM_URL_ID) {
        return 'export default "";';
      }
      return null;
    },
  };
}

export default defineConfig(({ mode }) => ({
  base: "./",
  plugins: mode === "android" ? [androidWasmStubPlugin(), react()] : [react()],
  build: {
    target: "es2022",
    outDir: mode === "android" ? "dist-android" : "dist",
    sourcemap: false,
  },
  server: {
    port: 5178,
  },
}));
