import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const css = readFileSync(new URL("./RunWidgets.module.css", import.meta.url), "utf8");

test("expanded tool output scrolls within its height and available width", () => {
  const output = css.match(/\.toolStep\s+:global\(\.out\)\s*\{([^}]+)\}/)?.[1] ?? "";
  assert.match(output, /\bmax-height:\s*360px;/);
  assert.match(output, /\boverflow:\s*auto;/);
  assert.match(output, /\bmin-width:\s*0;/);
  assert.match(output, /\bmax-width:\s*100%;/);
  const detail = css.match(/\.toolDetail\s*\{([^}]+)\}/)?.[1] ?? "";
  assert.match(detail, /\bmin-width:\s*0;/);
  const command = css.match(/\.toolDetail\s+:global\(\.cmd\)\s*\{([^}]+)\}/)?.[1] ?? "";
  assert.match(command, /\boverflow:\s*auto;/);
  const live = css.match(/\.toolStep\s+:global\(\.out\.live\)\s*\{([^}]+)\}/)?.[1] ?? "";
  assert.match(live, /\bmax-height:\s*none;/);
});
