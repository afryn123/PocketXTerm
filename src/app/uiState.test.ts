import { beforeEach, describe, expect, it } from "vitest";
import { clearDraft, isDraftDirty, loadDraft, loadTab, saveDraft, saveTab, type ConnectDraft } from "./uiState";

// Minimal in-memory sessionStorage for the node test environment.
class MemoryStorage {
  private data = new Map<string, string>();
  getItem(k: string) { return this.data.get(k) ?? null; }
  setItem(k: string, v: string) { this.data.set(k, v); }
  removeItem(k: string) { this.data.delete(k); }
  dump() { return [...this.data.values()].join("\n"); }
}

let storage: MemoryStorage;
beforeEach(() => {
  storage = new MemoryStorage();
  (globalThis as { window?: unknown }).window = { sessionStorage: storage };
});

const draft: ConnectDraft = { transport: "direct", host: "server.example", port: "2222", username: "deploy", authType: "password", save: true, name: "Prod", rememberCredentials: false };

describe("connect draft", () => {
  it("round-trips the non-secret fields", () => {
    saveDraft(draft);
    expect(loadDraft()).toEqual(draft);
    clearDraft();
    expect(loadDraft()).toBeNull();
  });

  it("preserves Cloudflare routes and defaults legacy drafts to direct", () => {
    saveDraft({ ...draft, transport: "cloudflareAccess" });
    expect(loadDraft()?.transport).toBe("cloudflareAccess");
    const { transport: ignored, ...legacy } = draft;
    void ignored;
    storage.setItem("px.ui.connectDraft", JSON.stringify(legacy));
    expect(loadDraft()?.transport).toBe("direct");
  });

  it("does not store an untouched form", () => {
    saveDraft({ ...draft, host: "", username: "", name: "", port: "22" });
    expect(loadDraft()).toBeNull();
    expect(isDraftDirty(null)).toBe(false);
  });

  it("never writes secrets, even if a caller passes them", () => {
    const withSecret = { ...draft, password: "hunter2-secret", privateKey: "KEY-MATERIAL", cloudflareToken: "DUMMY_CF_SECRET" } as ConnectDraft;
    saveDraft(withSecret);
    expect(storage.dump()).not.toContain("hunter2-secret");
    expect(storage.dump()).not.toContain("KEY-MATERIAL");
    expect(storage.dump()).not.toContain("DUMMY_CF_SECRET");
    expect(loadDraft()).toEqual(draft);
  });

  it("ignores corrupted or foreign data", () => {
    storage.setItem("px.ui.connectDraft", "{not json");
    expect(loadDraft()).toBeNull();
    storage.setItem("px.ui.connectDraft", JSON.stringify({ ...draft, authType: "agent" }));
    expect(loadDraft()).toBeNull();
  });
});

describe("tab", () => {
  it("remembers only known tabs", () => {
    expect(loadTab()).toBeNull();
    saveTab("connect");
    expect(loadTab()).toBe("connect");
    storage.setItem("px.ui.tab", "settings");
    expect(loadTab()).toBeNull();
  });
});
