import { createServer } from "vite";
import { spawn } from "node:child_process";
import { mkdtemp, rm, access } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

// Optional browser integration test: real xterm + the production touch handler.
const candidates = [process.env.CHROME_PATH, "C:/Program Files/Google/Chrome/Application/chrome.exe", "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe"].filter(Boolean);
let browser;
for (const candidate of candidates) {
  try { await access(candidate); browser = candidate; break; } catch {}
}
if (!browser) throw new Error("Set CHROME_PATH to a Chromium browser executable");
const profile = await mkdtemp(join(tmpdir(), "pocketxterm-scroll-test-"));
const server = await createServer({ server: { host: "127.0.0.1", port: 1423, strictPort: true, open: false }, clearScreen: false });
try {
  await server.listen();
  const { code, output } = await new Promise((resolve, reject) => {
    const child = spawn(browser, ["--headless=new", "--disable-gpu", "--disable-background-networking", "--no-first-run", "--no-default-browser-check", `--user-data-dir=${profile}`, "--dump-dom", "--virtual-time-budget=12000", "http://127.0.0.1:1423/tests/touch-scroll.html"], { windowsHide: true });
    let output = "";
    child.stdout.on("data", chunk => { output += chunk; });
    child.on("error", reject);
    const timer = setTimeout(() => { child.kill(); reject(new Error("Browser test timed out")); }, 90000);
    child.on("close", code => { clearTimeout(timer); resolve({ code, output }); });
  });
  const result = output.match(/<pre id="result">([\s\S]*?)<\/pre>/)?.[1] ?? "No test result";
  console.log(result);
  if (code !== 0 || !output.includes('data-result="passed"')) process.exitCode = 1;
} finally {
  await server.close();
  if (!profile.startsWith(join(tmpdir(), "pocketxterm-scroll-test-"))) throw new Error("Unexpected browser profile path");
  await rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
