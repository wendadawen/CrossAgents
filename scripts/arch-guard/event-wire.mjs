import assert from "node:assert/strict";
import { findMatchingDelim, splitTopLevel, stripComments } from "./common.mjs";

function takeBlock(source, header, label, rust = true) {
  const match = header.exec(source);
  assert.ok(match, `Cannot locate ${label}`);
  const start = match.index + match[0].length - 1;
  const open = source[start];
  const end = findMatchingDelim(source, start, open, open === "{" ? "}" : ")", { rust });
  assert.ok(end > start, `Unclosed ${label}`);
  return { body: source.slice(start + 1, end), rest: source.slice(end + 1) };
}

function rustEventTypes(kindSource, workSource) {
  const kind = stripComments(kindSource, { rust: true });
  const work = stripComments(workSource, { rust: true });

  // Follow the actual EventKind macro invocation and its single expansion arm.
  // If the composition changes, fail closed until the guard follows the new syntax.
  assert.match(kind, /^\s*mod\s+work\s*;/m);
  const invocation = takeBlock(kind, /\bwork::with_work_events!\s*\{/, "EventKind macro invocation");
  const event = takeBlock(invocation.body, /\bpub\s+enum\s+EventKind\s*\{/, "pub enum EventKind");
  assert.match(event.rest, /^\s*$/);
  const before = takeBlock(event.body, /^\s*before\s*\{/, "EventKind before variants");
  const after = takeBlock(before.rest, /^\s*after\s*\{/, "EventKind after variants");
  assert.match(after.rest, /^\s*$/);

  const macro = takeBlock(work, /\bmacro_rules!\s*with_work_events\s*\{/, "with_work_events macro");
  const matcher = takeBlock(macro.body, /^\s*\(/, "with_work_events matcher");
  const expansion = takeBlock(matcher.rest, /^\s*=>\s*\{/, "with_work_events expansion");
  assert.match(expansion.rest, /^\s*;?\s*$/);
  const emitted = takeBlock(expansion.body, /^\s*\$\(#\[\$attr\]\)\*\s*\$vis\s+enum\s+\$name\s*\{/, "expanded EventKind enum");
  assert.match(emitted.rest, /^\s*$/);
  const workVariants = emitted.body.match(/^\s*\$\(\$before\)\*([\s\S]*?)\$\(\$after\)\*\s*$/);
  assert.ok(workVariants, "EventKind expansion must splice both variant groups");

  const variants = [before.body, workVariants[1], after.body].flatMap((source) =>
    splitTopLevel(source, ",", { rust: true, trackAngles: true }).map((part) => part.trim()).filter(Boolean),
  );
  return variants.map((variant) => {
    // Every persistent variant has an explicit wire name. Field attributes are
    // nested in the variant payload, so they cannot supply its discriminant.
    const tag = variant.match(/^#\[\s*serde\s*\(\s*rename\s*=\s*"([^"]+)"\s*\)\s*\]\s*\w+\s*(?:[({]|$)/);
    assert.ok(tag, `EventKind variant without an explicit wire rename: ${variant}`);
    return tag[1];
  });
}

function tsEventTypes(eventSource) {
  const event = stripComments(eventSource, { backticks: true });
  const header = takeBlock(event, /\bexport\s+type\s+Event\s*=\s*\{/, "Event binding header", false);
  const union = takeBlock(header.rest, /^\s*&\s*\(/, "Event binding discriminant union", false);
  assert.match(union.rest, /^\s*;\s*$/);
  return splitTopLevel(union.body, "|").map((variant) => {
    const tag = variant.match(/^\s*\{\s*"type"\s*:\s*"([^"]+)"\s*[,}]/);
    assert.ok(tag, `Event binding variant without a wire discriminant: ${variant}`);
    return tag[1];
  });
}

export function assertEventWireParity(kindSource, workSource, eventSource) {
  const rust = rustEventTypes(kindSource, workSource);
  const ts = tsEventTypes(eventSource);
  const rsTypes = new Set(rust);
  const tsTypes = new Set(ts);
  assert.equal(rsTypes.size, rust.length, "Duplicate Rust EventKind wire event type");
  assert.equal(tsTypes.size, ts.length, "Duplicate Event binding wire event type");

  const onlyInRust = [...rsTypes].filter((type) => !tsTypes.has(type));
  const onlyInTs = [...tsTypes].filter((type) => !rsTypes.has(type));
  assert.deepEqual(onlyInRust, [], `Rust EventKind variants missing from packages/protocol/bindings/Event.ts: ${onlyInRust.join(", ")}`);
  assert.deepEqual(onlyInTs, [], `packages/protocol/bindings/Event.ts variants missing from Rust EventKind: ${onlyInTs.join(", ")}`);
  assert.ok(rsTypes.size >= 80);
  assert.equal(rsTypes.has("account.updated"), true);
  assert.equal(rsTypes.has("network.changed"), true);
}
