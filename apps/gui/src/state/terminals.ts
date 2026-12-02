import { api } from "../api";
import { useHubData } from "./hub";

export { terminalRelay } from "../api";

export function useRunRepo(run: string | undefined) {
  return useHubData(() => (run ? api.getRun(run) : Promise.resolve(null)), [run], () => false);
}

export function useTerminalList(enabled: boolean) {
  return useHubData(() => (enabled ? api.listTerminals() : Promise.resolve(null)), [], () => false);
}

export function resizeTerminal(id: string, body: { connection: string; cols: number; rows: number }) {
  return api.resizeTerminal(id, body);
}

export function terminalInput(id: string, body: { connection: string; seq: number; data: string }) {
  return api.terminalInput(id, body);
}

export function createTerminal(body: { cwd: string; project: string; cols: number; rows: number }) {
  return api.createTerminal(body);
}

export function closeTerminal(id: string) {
  return api.closeTerminal(id);
}

export function takeoverTerminal(id: string, body: { connection: string }) {
  return api.takeoverTerminal(id, body);
}
