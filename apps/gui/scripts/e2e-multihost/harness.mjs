import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createServer as createHttpServer } from "node:http";
import { extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const guiRoot = fileURLToPath(new URL("../../", import.meta.url));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export const noSandbox = Boolean(process.env.CA_SHOT_NO_SANDBOX || process.env.CI);
const screenshotArg = process.argv.find((a) => a.startsWith("--screenshots="))?.slice("--screenshots=".length);
const screenshotDir = screenshotArg ? resolve(screenshotArg) : null;
if (screenshotDir) mkdirSync(screenshotDir, { recursive: true });

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".woff2": "font/woff2",
  ".woff": "font/woff",
  ".webmanifest": "application/manifest+json",
};

export async function startFrontendServer(kind) {
  const distPath = kind === "android" ? "../mobile/dist" : "../desktop/dist";
  const distDir = join(guiRoot, distPath);
  if (existsSync(join(distDir, "index.html"))) {
    const server = createHttpServer((req, res) => {
      const reqPath = (req.url || "/").split("?")[0];
      const rel = reqPath === "/" ? "index.html" : reqPath.replace(/^\/+/, "");
      const filePath = resolve(distDir, rel);
      if (!filePath.startsWith(distDir) || !existsSync(filePath) || !statSync(filePath).isFile()) {
        res.writeHead(404);
        res.end("not found");
        return;
      }
      const ext = extname(filePath);
      res.writeHead(200, { "content-type": MIME[ext] || "application/octet-stream" });
      res.end(readFileSync(filePath));
    });
    await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
    const { port } = server.address();
    return {
      url: `http://127.0.0.1:${port}`,
      source: distPath,
      close: () => new Promise((ok) => server.close(ok)),
    };
  }

  assert.ok(!process.env.CI, `Missing built ${kind} bundle at ${distDir}`);
  const { createServer: createViteServer } = await import("vite");
  const vite = await createViteServer({
    root: guiRoot,
    configFile: join(guiRoot, "vite.config.ts"),
    mode: kind === "android" ? "android" : "tauri",
    logLevel: "error",
    cacheDir: join(guiRoot, `node_modules/.vite-e2e-${kind}`),
    server: { host: "127.0.0.1", port: 0, strictPort: false },
  });
  await vite.listen();
  const { port } = vite.httpServer.address();
  return {
    url: `http://127.0.0.1:${port}`,
    source: `vite-${kind}`,
    close: () => vite.close(),
  };
}

export async function waitUntil(page, expr, label, timeoutMs = 15_000, consoleErrors = []) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const val = await page.evaluate(expr);
    if (val) return val;
    await sleep(40);
  }
  const snippet = await page
    .evaluate("document.body ? document.body.innerText.slice(0, 400) : '<no body>'")
    .catch(() => "<eval failed>");
  const errs = consoleErrors.length ? `\nConsole errors:\n${consoleErrors.join("\n")}` : "";
  throw new Error(`Timed out waiting for: ${label}\nExpression: ${expr}\nVisible text:\n${snippet}${errs}`);
}

export async function saveShot(page, name) {
  if (!screenshotDir) return;
  const buf = await page.screenshot();
  writeFileSync(join(screenshotDir, name), buf);
}

export function assertNoLegacyCopy(text, context) {
  for (const banned of ["中心", "远端执行节点", "满血"]) {
    assert.equal(
      text.includes(banned),
      false,
      `[${context}] Rendered DOM must not contain legacy copy '${banned}'`,
    );
  }
}

export { sleep };
