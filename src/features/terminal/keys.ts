/**
 * Terminal key sequence generation for the mobile key toolbar and for
 * applying sticky modifiers (CTRL/ALT from the toolbar) to soft-keyboard input.
 * Sequences follow xterm conventions so remote programs (vim, tmux, htop,
 * readline) interpret them correctly.
 */

export interface Modifiers {
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
}

export const NO_MODIFIERS: Modifiers = { ctrl: false, alt: false, shift: false };

export type SpecialKey =
  | "esc"
  | "tab"
  | "enter"
  | "backspace"
  | "home"
  | "end"
  | "pageUp"
  | "pageDown"
  | "insert"
  | "delete"
  | "up"
  | "down"
  | "left"
  | "right"
  | "f1"
  | "f2"
  | "f3"
  | "f4"
  | "f5"
  | "f6"
  | "f7"
  | "f8"
  | "f9"
  | "f10"
  | "f11"
  | "f12";

const ESC = "\x1b";

/** xterm modifier parameter: 1 + shift(1) + alt(2) + ctrl(4). */
function modParam(m: Modifiers): number {
  return 1 + (m.shift ? 1 : 0) + (m.alt ? 2 : 0) + (m.ctrl ? 4 : 0);
}

function hasMods(m: Modifiers): boolean {
  return m.ctrl || m.alt || m.shift;
}

const CURSOR: Record<string, string> = { up: "A", down: "B", right: "C", left: "D", home: "H", end: "F" };
const TILDE: Record<string, number> = { insert: 2, delete: 3, pageUp: 5, pageDown: 6, f5: 15, f6: 17, f7: 18, f8: 19, f9: 20, f10: 21, f11: 23, f12: 24 };
const SS3_F: Record<string, string> = { f1: "P", f2: "Q", f3: "R", f4: "S" };

/**
 * @param appCursor true when the remote enabled application cursor keys
 *   (DECCKM), as vim and less do; arrows then use SS3 (ESC O A).
 */
export function specialKeySequence(key: SpecialKey, mods: Modifiers = NO_MODIFIERS, appCursor = false): string {
  switch (key) {
    case "esc":
      return mods.alt ? ESC + ESC : ESC;
    case "tab":
      // ASCII 0x09: the remote shell performs its own completion.
      return mods.shift ? `${ESC}[Z` : "\t";
    case "enter":
      return mods.alt ? ESC + "\r" : "\r";
    case "backspace":
      if (mods.ctrl) return "\x08";
      return mods.alt ? ESC + "\x7f" : "\x7f";
  }

  const cursor = CURSOR[key];
  if (cursor) {
    if (hasMods(mods)) return `${ESC}[1;${modParam(mods)}${cursor}`;
    return appCursor ? `${ESC}O${cursor}` : `${ESC}[${cursor}`;
  }

  const ss3 = SS3_F[key];
  if (ss3) return hasMods(mods) ? `${ESC}[1;${modParam(mods)}${ss3}` : `${ESC}O${ss3}`;

  const code = TILDE[key];
  if (code !== undefined) return hasMods(mods) ? `${ESC}[${code};${modParam(mods)}~` : `${ESC}[${code}~`;

  return "";
}

/** Control character for CTRL+<char>, or null when there is none. */
export function ctrlChar(ch: string): string | null {
  if (ch.length !== 1) return null;
  const c = ch.toLowerCase().charCodeAt(0);
  if (c >= 97 && c <= 122) return String.fromCharCode(c - 96); // a-z -> 0x01-0x1a
  switch (ch) {
    case "@":
    case " ":
    case "2":
      return "\x00";
    case "[":
    case "3":
      return ESC;
    case "\\":
    case "4":
      return "\x1c";
    case "]":
    case "5":
      return "\x1d";
    case "^":
    case "6":
      return "\x1e";
    case "_":
    case "-":
    case "7":
      return "\x1f";
    case "?":
    case "8":
      return "\x7f";
    default:
      return null;
  }
}

/**
 * Applies sticky toolbar modifiers to text typed on the soft keyboard.
 * Only a single typed character is modified; pastes and multi-character IME
 * commits pass through unchanged so they are never corrupted.
 */
export function applyModifiers(data: string, mods: Modifiers): string {
  if (!mods.ctrl && !mods.alt) return data;
  if ([...data].length !== 1) return data;
  let out = data;
  if (mods.ctrl) out = ctrlChar(data) ?? data;
  if (mods.alt) out = ESC + out;
  return out;
}

/** Ctrl shortcuts shown on the toolbar. */
export const CTRL_SHORTCUTS = ["c", "d", "z", "l", "a", "e", "r", "u", "w", "k"] as const;
