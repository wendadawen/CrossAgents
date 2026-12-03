import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { Readable } from "node:stream";
import type { IncomingMessage } from "node:http";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

/// `$CROSSAGENTS_HOME`, else `~/.crossagents` — the same rule as the hub.
function hubHome(): string {
  return process.env.CROSSAGENTS_HOME || join(homedir(), ".crossagents");
}

async function readBody(req: IncomingMessage): Promise<string | undefined> {
  const chunks: Buffer[] = [];
  for await (const chunk of req) chunks.push(chunk as Buffer);
  return chunks.length ? Buffer.concat(chunks).toString("utf8") : undefined;
}

/// Dev-server only: lets the frontend run in a plain browser (`npm run dev`) by forwarding
/// `/v1/*` to the hub with the bearer token, like the Tauri backend does in the desktop app.
function hubProxy(): Plugin {
  return {
    name: "crossagents-hub-proxy",
    configureServer(server) {
      server.middlewares.use("/v1", async (req, res) => {
        const abort = new AbortController();
        res.on("close", () => abort.abort());
        try {
          const home = hubHome();
          const { port } = JSON.parse(readFileSync(join(home, "hub.json"), "utf8"));
          const token = readFileSync(join(home, "token"), "utf8").trim();
          const headers: Record<string, string> = { authorization: `Bearer ${token}` };
          for (const name of ["content-type", "accept", "last-event-id"]) {
            const value = req.headers[name];
            if (typeof value === "string") headers[name] = value;
          }
          const upstream = await fetch(`http://127.0.0.1:${port}${req.originalUrl}`, {
            method: req.method,
            headers,
            body: req.method === "GET" || req.method === "HEAD" ? undefined : await readBody(req),
            signal: abort.signal,
          });
          res.writeHead(upstream.status, {
            "content-type": upstream.headers.get("content-type") ?? "application/octet-stream",
            "cache-control": "no-cache",
          });
          // Send headers now: a live event stream may have nothing to write for a while.
          res.flushHeaders();
          if (upstream.body) {
            const body = Readable.fromWeb(upstream.body as never);
            // Aborting a stream (the page reloads mid-SSE) errors it; unhandled, that kills Vite.
            body.on("error", () => res.destroy());
            body.pipe(res);
          } else {
            res.end();
          }
        } catch (err) {
          if (abort.signal.aborted) return;
          res.writeHead(502, { "content-type": "application/json" });
          res.end(JSON.stringify({ error: { code: "internal", message: `cannot reach the hub: ${err}` } }));
        }
      });
    },
  };
}

/// Dev-server only: the React refresh preamble is an inline script and HMR uses a WebSocket,
/// which the strict CSP in index.html forbids. Builds keep the strict policy.
function devCsp(): Plugin {
  return {
    name: "crossagents-dev-csp",
    apply: "serve",
    transformIndexHtml: (html) =>
      html
        .replace("script-src 'self'", "script-src 'self' 'unsafe-inline'")
        .replace("connect-src 'self'", "connect-src 'self' ws://localhost:* ws://127.0.0.1:*"),
  };
}

/** The commit this page is built from (`__BUILD__.commit`); undefined outside a git checkout. */
function gitCommit(): string | undefined {
  if (process.env.CROSSAGENTS_COMMIT) return process.env.CROSSAGENTS_COMMIT;
  try {
    return execFileSync("git", ["rev-parse", "--short=7", "HEAD"], { encoding: "utf8" }).trim() || undefined;
  } catch {
    return undefined;
  }
}

const wasmStubPath = fileURLToPath(new URL("./src/remote/wasmStub.ts", import.meta.url));
const VIRTUAL_WASM_URL_ID = "\0virtual:wasm-stub-url";

function wasmStubPlugin(): Plugin {
  return {
    name: "crossagents-wasm-stub",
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

function remoteHtmlPlugin(target: "android" | "web"): Plugin {
  const csp =
    target === "web"
      ? "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' blob: mediastream:; connect-src 'self' https: wss: http: ws:; worker-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'"
      : "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' blob: mediastream:; connect-src 'self' ipc: http://ipc.localhost https: wss: http: ws:; object-src 'none'; base-uri 'none'; form-action 'none'";
  const headTags = [
    '<meta name="viewport" content="width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no, viewport-fit=cover, interactive-widget=resizes-content" />',
    '    <meta name="apple-mobile-web-app-capable" content="yes" />',
    '    <meta name="mobile-web-app-capable" content="yes" />',
    '    <meta name="apple-mobile-web-app-title" content="CrossAgents" />',
    '    <meta name="theme-color" content="#111113" media="(prefers-color-scheme: dark)" />',
    '    <meta name="theme-color" content="#f5f5f7" media="(prefers-color-scheme: light)" />',
    '    <link rel="icon" type="image/png" href="./icon-192.png" />',
    ...(target === "web"
      ? [
          '    <link rel="manifest" href="./manifest.webmanifest" />',
          '    <link rel="apple-touch-icon" href="./apple-touch-icon.png" />',
        ]
      : []),
  ].join("\n");

  return {
    name: "crossagents-remote-html",
    transformIndexHtml: (html: string) =>
      html
        .replace(/<meta[^>]*http-equiv="Content-Security-Policy"[^>]*>/i, `<meta http-equiv="Content-Security-Policy" content="${csp}" />`)
        .replace(/<meta\s+name="viewport"[^>]*>/i, headTags),
  };
}

// Keep third-party licenses in the frontend bundle itself on every target.
function noticesPlugin(): Plugin {
  return {
    name: "crossagents-third-party-notices",
    apply: "build",
    generateBundle() {
      this.emitFile({
        type: "asset",
        fileName: "third-party-notices.txt",
        source: readFileSync(new URL("../../NOTICE", import.meta.url), "utf8"),
      });
    },
  };
}

export default defineConfig(({ command, mode }) => {
  // `npm run preview:mock` (or VITE_MOCK=1): the page answers itself with made-up data, no hub
  // needed (src/dev/). Everything behind `__MOCK__` is dropped from other builds.
  const target: "desktop" | "android" | "web" =
    mode === "android" ? "android" : mode === "pwa" ? "web" : "desktop";
  const mock = target === "desktop" && (mode === "mock" || process.env.VITE_MOCK === "1");
  return {
    // Relative asset URLs: the packaged app loads dist/index.html from a file:// URL.
    base: "./",
    publicDir: target === "desktop" ? false : "public-pwa",
    plugins: [
      ...(target !== "web" ? [wasmStubPlugin()] : []),
      ...(target !== "desktop" ? [remoteHtmlPlugin(target)] : []),
      react(),
      noticesPlugin(),
      ...(mock ? [] : [hubProxy()]),
      devCsp(),
      ...(mode === "tauri" ? [{
        name: "crossagents-tauri-csp",
        transformIndexHtml: (html: string) => html
          .replace("connect-src 'self'", "connect-src 'self' ipc: http://ipc.localhost"),
      }] : []),
    ],
    define: {
      __MOCK__: JSON.stringify(mock),
      __TARGET__: JSON.stringify(target),
      __BUILD__: JSON.stringify({
        version: JSON.parse(readFileSync(new URL("package.json", import.meta.url), "utf8")).version,
        commit: gitCommit(),
        dev: command === "serve",
      }),
    },
    resolve: {
      alias: [
        { find: "@crossagents/link-wasm", replacement: fileURLToPath(new URL("../../packages/link-wasm/pkg", import.meta.url)) },
        { find: "@bindings", replacement: fileURLToPath(new URL("../../packages/protocol/bindings", import.meta.url)) },
        { find: "@crossagents/protocol", replacement: fileURLToPath(new URL("../../packages/protocol/src/index.ts", import.meta.url)) },
        { find: /^@crossagents\/core$/, replacement: fileURLToPath(new URL("../../packages/core/src/index.ts", import.meta.url)) },
        { find: "@crossagents/core", replacement: fileURLToPath(new URL("../../packages/core/src", import.meta.url)) },
      ],
    },
    clearScreen: false,
    server: { port: 1420, strictPort: !mock, watch: { ignored: ["**/target/**", "**/release/**"] } },
    build: { target: "es2022" },
  };
});
