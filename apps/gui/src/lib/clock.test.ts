import assert from "node:assert/strict";
import { test } from "node:test";
import { CLOCK_TICK_MS, createClockStore, type ClockDocument } from "./clock.ts";

function fakeEnv(initialVisible = true) {
  let time = 1_000_000;
  let nextId = 1;
  let intervalCalls = 0;
  let clearCalls = 0;
  const activeTimers = new Map<number, { fn: () => void; ms: number }>();
  const visListeners = new Set<() => void>();
  const doc: ClockDocument & { visibilityState: string } = {
    visibilityState: initialVisible ? "visible" : "hidden",
    addEventListener(type, listener) {
      if (type === "visibilitychange") visListeners.add(listener);
    },
    removeEventListener(type, listener) {
      if (type === "visibilitychange") visListeners.delete(listener);
    },
  };

  return {
    doc,
    get time() {
      return time;
    },
    set time(v: number) {
      time = v;
    },
    get intervalCalls() {
      return intervalCalls;
    },
    get clearCalls() {
      return clearCalls;
    },
    activeCount: () => activeTimers.size,
    visListenerCount: () => visListeners.size,
    step(ms = CLOCK_TICK_MS) {
      time += ms;
      for (const t of [...activeTimers.values()]) t.fn();
    },
    setVisibility(state: "visible" | "hidden") {
      doc.visibilityState = state;
      for (const fn of [...visListeners]) fn();
    },
    deps: {
      now: () => time,
      getDocument: () => doc,
      setInterval(fn: () => void, ms: number) {
        intervalCalls++;
        const id = nextId++;
        activeTimers.set(id, { fn, ms });
        return id as unknown as ReturnType<typeof setInterval>;
      },
      clearInterval(id: ReturnType<typeof setInterval>) {
        clearCalls++;
        activeTimers.delete(id as unknown as number);
      },
    },
  };
}

test("shares one 1s interval across multiple subscribers and cleans up on last unsubscribe", () => {
  const env = fakeEnv(true);
  const store = createClockStore(env.deps);

  assert.equal(env.activeCount(), 0);
  assert.equal(store.isRunning(), false);

  let ticksA = 0;
  let ticksB = 0;
  env.time = 2_000;
  const offA = store.subscribe(() => ticksA++);
  const offB = store.subscribe(() => ticksB++);

  assert.equal(store.subscriberCount(), 2);
  assert.equal(store.getNow(), 2_000);
  assert.equal(env.intervalCalls, 1);
  assert.equal(env.activeCount(), 1);
  assert.equal(env.visListenerCount(), 1);

  env.step();
  assert.equal(store.getNow(), 3_000);
  assert.equal(ticksA, 1);
  assert.equal(ticksB, 1);

  offA();
  assert.equal(store.subscriberCount(), 1);
  assert.equal(env.activeCount(), 1);

  offB();
  assert.equal(store.subscriberCount(), 0);
  assert.equal(env.activeCount(), 0);
  assert.equal(env.clearCalls, 1);
  assert.equal(env.visListenerCount(), 0);
});

test("pauses while document is hidden and resumes with an immediate tick on visibilitychange", () => {
  const env = fakeEnv(true);
  const store = createClockStore(env.deps);
  let ticks = 0;
  const off = store.subscribe(() => ticks++);

  assert.equal(store.isRunning(), true);
  env.setVisibility("hidden");
  assert.equal(store.isRunning(), false);
  assert.equal(env.activeCount(), 0);

  env.time += 15_000;
  assert.equal(ticks, 0);

  env.setVisibility("visible");
  assert.equal(ticks, 1);
  assert.equal(store.getNow(), 1_015_000);
  assert.equal(store.isRunning(), true);
  assert.equal(env.activeCount(), 1);

  off();
});

test("does not start an interval if subscribed while document is hidden", () => {
  const env = fakeEnv(false);
  const store = createClockStore(env.deps);
  let ticks = 0;
  const off = store.subscribe(() => ticks++);

  assert.equal(store.isRunning(), false);
  assert.equal(env.intervalCalls, 0);

  env.time += 5_000;
  env.setVisibility("visible");
  assert.equal(ticks, 1);
  assert.equal(store.getNow(), 1_005_000);
  assert.equal(env.intervalCalls, 1);

  off();
});
