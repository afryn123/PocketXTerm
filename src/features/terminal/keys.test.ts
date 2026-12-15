import { describe, expect, it } from "vitest";
import { applyModifiers, ctrlChar, specialKeySequence, NO_MODIFIERS } from "./keys";

describe("specialKeySequence", () => {
  it("sends a real TAB (0x09) for native completion", () => {
    expect(specialKeySequence("tab")).toBe("\x09");
  });

  it("sends back-tab for shift+tab", () => {
    expect(specialKeySequence("tab", { ...NO_MODIFIERS, shift: true })).toBe("\x1b[Z");
  });

  it("uses CSI arrows normally and SS3 in application cursor mode", () => {
    expect(specialKeySequence("up")).toBe("\x1b[A");
    expect(specialKeySequence("left", NO_MODIFIERS, true)).toBe("\x1bOD");
  });

  it("encodes modifiers on arrows", () => {
    expect(specialKeySequence("right", { ctrl: true, alt: false, shift: false })).toBe("\x1b[1;5C");
    expect(specialKeySequence("up", { ctrl: false, alt: true, shift: true })).toBe("\x1b[1;4A");
  });

  it("encodes navigation and editing keys", () => {
    expect(specialKeySequence("home")).toBe("\x1b[H");
    expect(specialKeySequence("end")).toBe("\x1b[F");
    expect(specialKeySequence("pageUp")).toBe("\x1b[5~");
    expect(specialKeySequence("pageDown")).toBe("\x1b[6~");
    expect(specialKeySequence("insert")).toBe("\x1b[2~");
    expect(specialKeySequence("delete")).toBe("\x1b[3~");
    expect(specialKeySequence("esc")).toBe("\x1b");
  });

  it("encodes function keys", () => {
    expect(specialKeySequence("f1")).toBe("\x1bOP");
    expect(specialKeySequence("f5")).toBe("\x1b[15~");
    expect(specialKeySequence("f12")).toBe("\x1b[24~");
  });
});

describe("ctrlChar", () => {
  it("maps letters to control codes", () => {
    expect(ctrlChar("c")).toBe("\x03");
    expect(ctrlChar("C")).toBe("\x03");
    expect(ctrlChar("d")).toBe("\x04");
    expect(ctrlChar("z")).toBe("\x1a");
    expect(ctrlChar("a")).toBe("\x01");
  });

  it("maps punctuation", () => {
    expect(ctrlChar("[")).toBe("\x1b");
    expect(ctrlChar("\\")).toBe("\x1c");
    expect(ctrlChar(" ")).toBe("\x00");
    expect(ctrlChar("?")).toBe("\x7f");
  });

  it("returns null for unmappable input", () => {
    expect(ctrlChar("é")).toBeNull();
    expect(ctrlChar("ab")).toBeNull();
  });
});

describe("applyModifiers", () => {
  it("passes text through without modifiers", () => {
    expect(applyModifiers("ls -la", NO_MODIFIERS)).toBe("ls -la");
  });

  it("applies ctrl and alt to a single typed character", () => {
    expect(applyModifiers("c", { ctrl: true, alt: false, shift: false })).toBe("\x03");
    expect(applyModifiers("b", { ctrl: false, alt: true, shift: false })).toBe("\x1bb");
    expect(applyModifiers("x", { ctrl: true, alt: true, shift: false })).toBe("\x1b\x18");
  });

  it("never modifies pastes or multi-character IME commits", () => {
    expect(applyModifiers("hello", { ctrl: true, alt: false, shift: false })).toBe("hello");
  });

  it("treats a single emoji as one character", () => {
    expect(applyModifiers("😀", { ctrl: false, alt: true, shift: false })).toBe("\x1b😀");
  });
});
