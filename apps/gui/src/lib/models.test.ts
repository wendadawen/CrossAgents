import assert from "node:assert/strict";
import { test } from "node:test";
import { chatTitle, effortOf, groupModels, modelFamily, prettyModel, shortModelLabel, speedOf, vendorLabel, workerModelFor } from "./models.ts";
import { effortLabel, effortLevels, resolvedEnabledSet, selectAll, selectNone, selectOnly, speedKept, speedLabel, speedsOf, toggleModels } from "./modelSelection.ts";

test("models fall into their family, whatever gateway prefix they carry", () => {
  const family = (m: string) => modelFamily(m).key;
  assert.equal(family("claude-4.6-opus-1m-context"), "claude");
  assert.equal(family("opus"), "claude");
  assert.equal(family("gpt-6.1-sol"), "openai");
  assert.equal(family("tokenhub_deepseek-v4-flash"), "deepseek");
  assert.equal(family("ext-glm-5.2"), "glm");
  assert.equal(family("tokenhub_kimi-k3"), "kimi");
  assert.equal(family("hy3-preview"), "hunyuan");
  assert.equal(family("hunyuan-2.0-thinking"), "hunyuan");
  assert.equal(family("hy4-preview-ioa"), "hunyuan");
  assert.equal(family("minimax-m3-ioa"), "minimax");
  assert.equal(family("echo"), "other");
  assert.equal(family("mimo-v2.6-pro"), "mimo");
  assert.equal(family("grok-4.2"), "grok");
  assert.equal(family("doubao-seed-1.6"), "doubao");
});

test("groups come in a fixed order, newest model first", () => {
  const groups = groupModels(["echo", "glm-5", "claude-opus-5", "glm-5.3", "claude-4.6-sonnet", "gpt-5.4"]);
  assert.deepEqual(
    groups.map((g) => g.key),
    ["claude", "openai", "glm", "other"],
  );
  assert.deepEqual(groups.find((g) => g.key === "glm")?.models, ["glm-5.3", "glm-5"]);
  const glm = groupModels(["ext-glm-5.2", "glm-5.2", "tokenhub_glm-5.3-flash", "glm-4.7", "glm-5.3-flash"])[0].models;
  assert.deepEqual(glm, ["glm-5.3-flash", "tokenhub_glm-5.3-flash", "glm-5.2", "ext-glm-5.2", "glm-4.7"]);
  const claude = groupModels(["claude-4.8-opus", "claude-opus-5", "claude-sonnet-5.5", "claude-5-sonnet", "claude-4.5-sonnet"])[0].models;
  assert.deepEqual(claude, ["claude-sonnet-5.5", "claude-5-sonnet", "claude-opus-5", "claude-4.8-opus", "claude-4.5-sonnet"]);
});

test("ModelSelection operations toggle cleanly and allow turning off the last model", () => {
  const all = ["a", "b", "c", "d"];
  assert.deepEqual(toggleModels(all, { mode: "selected", models: ["a"] }, ["c", "b"], true), {
    mode: "selected",
    models: ["a", "b", "c"],
  });
  assert.deepEqual(toggleModels(all, { mode: "selected", models: ["a", "b"] }, ["c", "d"], true), selectAll());
  assert.deepEqual(toggleModels(all, { mode: "selected", models: ["a", "b", "c"] }, ["a"], false), {
    mode: "selected",
    models: ["b", "c"],
  });
  // Removing the last enabled model cleanly returns { mode: "none" }.
  assert.deepEqual(toggleModels(all, { mode: "selected", models: ["a"] }, ["a"], false), selectNone());
  assert.deepEqual(toggleModels(["a"], selectAll(), ["a"], false), selectNone());
  assert.deepEqual(selectOnly(all, ["d", "b"]), { mode: "selected", models: ["b", "d"] });
  assert.deepEqual(selectOnly(all, all), selectAll());
  assert.deepEqual(selectOnly(all, []), selectNone());
  assert.deepEqual([...resolvedEnabledSet(all, selectAll())], all);
  assert.deepEqual([...resolvedEnabledSet(all, selectNone())], []);
  assert.deepEqual([...resolvedEnabledSet(all, { mode: "selected", models: ["c", "missing", "a"] })], ["c", "a"]);
});

test("model ids read like names", () => {
  assert.equal(prettyModel("claude-opus-4-1"), "Opus 4.1");
  assert.equal(prettyModel("claude-sonnet-4-5"), "Sonnet 4.5");
  assert.equal(prettyModel("gpt-5-codex"), "GPT-5 Codex");
  assert.equal(prettyModel("gpt-5-mini"), "GPT-5 Mini");
  assert.equal(prettyModel("opus"), "Opus");
  assert.equal(vendorLabel("codex"), "Codex");
});

test("workers get the cheap sibling when there is one", () => {
  assert.equal(workerModelFor(["claude-opus-4-1", "claude-sonnet-4-5", "claude-haiku-4-5"], "claude-opus-4-1"), "claude-sonnet-4-5");
  assert.equal(workerModelFor(["gpt-5-codex", "gpt-5"], "gpt-5-codex"), "gpt-5-codex");
});

test("a chip writes the model's own name, not the gateway's", () => {
  // Account metadata spells a gateway's model out to its full width; a chip has no room for that.
  assert.equal(shortModelLabel("Tokenhub Deepseek V4.1 Flash"), "DeepSeek V4.1 Flash");
  assert.equal(shortModelLabel("Ext Glm 5.3 Flash"), "GLM 5.3 Flash");
  assert.equal(shortModelLabel("Claude Opus 5.5"), "Claude Opus 5.5");
  assert.equal(shortModelLabel("Tokenhub"), "Tokenhub");
  assert.equal(shortModelLabel("  Tokenhub   Deepseek V4 Pro "), "DeepSeek V4 Pro");
});

test("chats are titled by their first line", () => {
  assert.equal(chatTitle("  修一下登录页\n细节如下……"), "修一下登录页");
  assert.equal(chatTitle("a".repeat(30), 10), "aaaaaaaaa…");
});

test("effort levels come from the plugin, and from an agent's config", () => {
  assert.deepEqual(effortLevels(["minimal", "low", "turbo"]), [
    { value: "minimal", label: "Minimal" },
    { value: "low", label: "Low" },
    { value: "turbo", label: "turbo" },
  ]);
  assert.deepEqual(effortLevels([]), []);
  assert.deepEqual(effortLevels(undefined), []);
  // The models' own names, in English.
  assert.deepEqual(
    ["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"].map(effortLabel),
    ["None", "Minimal", "Low", "Medium", "High", "Extra High", "Max", "Ultra"],
  );
  assert.equal(effortOf({ effort: "high", account: "a" }), "high");
  assert.equal(effortOf(null), undefined);
  assert.equal(effortOf({ effort: "" }), undefined);
});

test("speed tiers come from the plugin per model, and from an agent's config", () => {
  const fast = { id: "priority", name: "Fast" };
  const ultra = { id: "ultrafast", name: "Ultrafast" };
  const plugin = { speeds_by_model: { "gpt-6.2-sol": [fast, ultra], "gpt-6.1-terra": [fast] } };
  assert.deepEqual(speedsOf(plugin, "gpt-6.2-sol"), [fast, ultra]);
  assert.deepEqual(speedsOf(plugin, "other"), []);
  assert.deepEqual(speedsOf(plugin, null), []);
  assert.deepEqual(speedsOf(undefined, "gpt-6.2-sol"), []);
  assert.deepEqual(speedsOf({}, "gpt-6.2-sol"), []);
  // The name is the CLI's own; a tier it no longer lists keeps its id.
  assert.equal(speedLabel([fast, ultra], "ultrafast"), "Ultrafast");
  assert.equal(speedLabel([fast], "ultrafast"), "ultrafast");
  // A model that does not offer the picked tier goes back to Standard.
  assert.equal(speedKept([fast, ultra], "ultrafast"), "ultrafast");
  assert.equal(speedKept([fast], "ultrafast"), "");
  assert.equal(speedKept([], "priority"), "");
  assert.equal(speedKept([fast], undefined), "");
  assert.equal(speedOf({ speed: "priority", effort: "high" }), "priority");
  assert.equal(speedOf({ speed: "" }), undefined);
  assert.equal(speedOf(null), undefined);
});
