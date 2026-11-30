// The build target. Only platform/ and main.tsx read it; everything else asks `can.*`.

export type Target = "desktop" | "android" | "web";

export function getTarget(): Target {
  return typeof __TARGET__ === "undefined" ? "desktop" : __TARGET__;
}
