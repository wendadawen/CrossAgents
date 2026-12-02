import { isTauriAndroid, TauriNativeIrohTransport } from "../nativeBridge";
import type { PairingRecord } from "../types";
import { DirectHttpTransport } from "./directTransport";
import { IrohWasmTransport } from "./irohTransport";
import type { HubTransport } from "../transportContract";

export * from "../transportContract";
export * from "./diagnostics";
export * from "./wasmLoader";
export * from "./irohTransport";
export * from "./directTransport";

export async function connectTransport(
  record: PairingRecord,
  onStage?: (detail: string) => void,
): Promise<HubTransport> {
  if (record.mode === "direct") {
    return new DirectHttpTransport(record);
  }
  if (isTauriAndroid()) {
    return TauriNativeIrohTransport.connect(record, onStage);
  }
  return IrohWasmTransport.connect(record, onStage);
}
