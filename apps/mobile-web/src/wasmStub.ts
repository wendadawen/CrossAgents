// Stub replacing WASM bindings when bundling for Tauri native Android.
export default async function init(_moduleOrPath?: unknown): Promise<void> {
  throw new Error("WASM transport is disabled in the Tauri Android build");
}

export function decode_invite(_code: string): string {
  throw new Error("WASM transport is disabled in the Tauri Android build");
}

export async function redeem_invite(_code: string, _deviceName: string, _os: string): Promise<string> {
  throw new Error("WASM transport is disabled in the Tauri Android build");
}

export class WasmLinkSession {
  static async connect(_configJson: string): Promise<WasmLinkSession> {
    throw new Error("WASM transport is disabled in the Tauri Android build");
  }

  async request(_method: string, _path: string, _body?: string): Promise<string> {
    throw new Error("WASM transport is disabled in the Tauri Android build");
  }

  async subscribe_events(
    _since: number | undefined,
    _onEvent: (json: string) => void,
    _onError: (errJson: string) => void,
  ): Promise<{ cancel(): void }> {
    throw new Error("WASM transport is disabled in the Tauri Android build");
  }

  is_closed(): boolean {
    return true;
  }

  async close(): Promise<void> {}
}
