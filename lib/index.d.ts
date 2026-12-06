export interface EvalOptions {
  strict?: boolean;
  json?: boolean;
  baseDir?: string;
}

export interface ExportOptions {
  annotate?: boolean;
  quality?: number;
}

export interface StrataSession {
  eval(code: string, options?: EvalOptions): string;
  inspect(layer?: string): string;
  tx(action: "checkpoint" | "rollback" | "undo" | "reset", tag?: string): string;
  exportBytes(ext: string, options?: ExportOptions): Uint8Array;
  dispose(): void;
}

export interface StrataEngine {
  putAsset(name: string, dataBytes: Uint8Array): void;
  spec(topic?: string | null, gbnf?: boolean): string;
  createSession(): StrataSession;
}

export function loadStrata(wasmUrlOrBytes?: URL | string | Uint8Array): Promise<StrataEngine>;
