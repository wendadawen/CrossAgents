/** Starts something new on the start page in `mode` (the page listens when already open). */
export function startNew(mode: "chat" | "run") {
  try {
    localStorage.setItem("crossagents.mode", JSON.stringify(mode));
  } catch {
    // The start page then keeps its mode.
  }
  window.dispatchEvent(new CustomEvent("crossagents:mode", { detail: mode }));
  window.location.hash = "/new";
}
