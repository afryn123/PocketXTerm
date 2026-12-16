import { describe, expect, it } from "vitest";
import type { SavedConnection } from "@/lib/tauri";
import { canKeepCredentials } from "./editConnection";

const saved: SavedConnection = {
  id: "1",
  name: "Prod",
  host: "server.example",
  port: 22,
  username: "deploy",
  authType: "password",
  hasCredentials: true,
  createdAt: 0,
  lastUsedAt: null,
};
const same = { host: "server.example", port: 22, username: "deploy", authType: "password" as const };

describe("canKeepCredentials", () => {
  it("allows keeping for the same server and account", () => {
    expect(canKeepCredentials(saved, same)).toBe(true);
    expect(canKeepCredentials(saved, { ...same, host: " SERVER.example " })).toBe(true);
  });

  it("refuses when the target or auth type changes", () => {
    expect(canKeepCredentials(saved, { ...same, host: "other.example" })).toBe(false);
    expect(canKeepCredentials(saved, { ...same, port: 2222 })).toBe(false);
    expect(canKeepCredentials(saved, { ...same, transport: "cloudflareAccess" })).toBe(false);
    expect(canKeepCredentials(saved, { ...same, transport: "warp" })).toBe(false);
    expect(canKeepCredentials(saved, { ...same, username: "root" })).toBe(false);
    expect(canKeepCredentials(saved, { ...same, authType: "privateKey" })).toBe(false);
  });

  it("has nothing to keep without stored credentials", () => {
    expect(canKeepCredentials({ ...saved, hasCredentials: false }, same)).toBe(false);
  });
});
