import { invoke } from "@tauri-apps/api/core";

interface Reply { id: string; data: string; cursor: number; gap: boolean; running: boolean; eof: boolean; sessions: { id: string; running: boolean }[] }
const call = (command: number, args: Record<string, unknown> = {}) => invoke<Reply>("local_call", { args: { command, ...args } });
export const localShell = {
  open: (cols: number, rows: number) => call(1, { cols, rows }),
  write: (id: string, data: Uint8Array) => {
    // The native input limit is 64 KiB; avoid a spread with a large argument list.
    let text = ""; for (const byte of data) text += String.fromCharCode(byte);
    return call(2, { id, data: btoa(text) });
  },
  resize: (id: string, cols: number, rows: number) => call(3, { id, cols, rows }),
  read: (id: string, cursor: number) => call(4, { id, cursor }),
  close: (id: string) => call(5, { id }),
  list: () => call(7),
};
export function decodeLocalOutput(encoded: string): Uint8Array {
  const text = atob(encoded); const bytes = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i);
  return bytes;
}
