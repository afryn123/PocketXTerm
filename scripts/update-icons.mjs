import { cpSync, existsSync, mkdtempSync, rmSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { basename, dirname, join, resolve } from "node:path";
import { tmpdir } from "node:os";

const root = fileURLToPath(new URL("../", import.meta.url));
// An explicit staging folder makes the CLI emit every platform's assets in
// one place, even when the Android project has already been initialized.
const output = mkdtempSync(join(tmpdir(), "pocketxterm-icons-"));
try {
  const result = spawnSync(process.execPath, [
    join(root, "node_modules/@tauri-apps/cli/tauri.js"),
    "icon",
    "src-tauri/icon-config.json",
    "--output",
    output,
  ], { cwd: root, stdio: "inherit" });

  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`Icon generation failed (${result.status})`);

  cpSync(output, join(root, "src-tauri/icons"), { recursive: true });
  const androidResources = join(root, "src-tauri/gen/android/app/src/main/res");
  if (existsSync(androidResources)) {
    cpSync(join(output, "android"), androidResources, { recursive: true });
  }
} finally {
  if (dirname(resolve(output)) !== resolve(tmpdir()) || !basename(output).startsWith("pocketxterm-icons-")) {
    throw new Error("Unexpected icon staging directory");
  }
  rmSync(output, { recursive: true, force: true });
}
