export interface EvalOptions {
  strict?: boolean;
  json?: boolean;
  baseDir?: string;
}

export interface ExportOptions {
  annotate?: boolean;
  quality?: number;
}

export interface KalqueSession {
  eval(code: string, options?: EvalOptions): string;
  inspect(layer?: string): string;
  tx(action: "checkpoint" | "rollback" | "undo" | "reset", tag?: string): string;
  exportBytes(ext: string, options?: ExportOptions): Uint8Array;
  dispose(): void;
}

export interface KalqueEngine {
  putAsset(name: string, dataBytes: Uint8Array): void;
  spec(topic?: string | null, gbnf?: boolean): string;
  listFonts(filter?: string | null): string;
  createSession(): KalqueSession;
}

export function loadKalque(wasmUrlOrBytes?: URL | string | Uint8Array): Promise<KalqueEngine>;
