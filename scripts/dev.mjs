import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { existsSync, mkdirSync, openSync } from "node:fs";
import { resolve } from "node:path";
import { homedir } from "node:os";

const production = process.argv.includes("--production");
const backendOnly = process.argv.includes("--backend-only");
const token = randomBytes(32).toString("hex");
const env = {
  ...process.env,
  MACBOT_TOKEN: token,
  MACBOT_API_URL: "http://127.0.0.1:8765/api",
  PATH: `${resolve(homedir(), ".cargo", "bin")};${process.env.PATH}`,
  UV_PROJECT_ENVIRONMENT: process.env.UV_PROJECT_ENVIRONMENT || resolve(process.env.LOCALAPPDATA || homedir(), "MacBot/Development/Python"),
};
mkdirSync("logs", { recursive: true });
if (process.argv.includes("--test-backend")) {
  const log = openSync("logs/test-backend.log", "w");
  const result = spawnSync("uv", ["run", "--locked", "--directory", "backend", "--extra", "dev", "pytest", "-q"],
    { env, stdio: ["ignore", log, log], windowsHide: true });
  console.log(`Backend tests ${result.status === 0 ? "passed" : "failed"}. See logs/test-backend.log.`);
  process.exit(result.status ?? 1);
}
const children = [];
let stopping = false;
function launch(command, args, name) {
  const fd = openSync(`logs/${name}.log`, "a");
  const child = spawn(command, args, { env, stdio: ["ignore", fd, fd], windowsHide: true });
  children.push(child);
  child.on("error", (error) => {
    console.error(`${name}: ${error.message}`);
    stop(1);
  });
  child.on("exit", (code) => {
    if (!stopping) {
      console.log(`${name} stopped (${code}). See logs/${name}.log`);
      stop(code ?? 1);
    }
  });
  return child;
}
function stop(code = 0) {
  if (stopping) return;
  stopping = true;
  for (const child of children) {
    if (child.exitCode !== null) continue;
    if (process.platform === "win32")
      spawn("taskkill", ["/pid", String(child.pid), "/t", "/f"], { stdio: "ignore", windowsHide: true });
    else child.kill("SIGTERM");
  }
  setTimeout(() => process.exit(code), 700);
}
process.on("SIGINT", () => stop());
process.on("SIGTERM", () => stop());
async function waitFor(url, headers = {}) {
  for (let i = 0; i < 360; i++) {
    if (stopping) throw new Error("Startup interrupted");
    try {
      if ((await fetch(url, { headers, signal: AbortSignal.timeout(1000) })).ok) return;
    } catch {}
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  throw new Error(`${url} did not respond. See logs/.`);
}
try {
  if (!backendOnly && !production && spawnSync("cargo", ["--version"], { env, windowsHide: true }).error) {
    throw new Error("Install Rust/Cargo to run the desktop app, or use npm run dev:backend for the API alone.");
  }
  const executable = resolve("desktop/target/release/macbot.exe");
  if (production && !existsSync(executable)) {
    throw new Error("The desktop executable is missing. Run npm run build:desktop before npm start.");
  }
  const preparationLog = openSync("logs/dev-engine-preparation.log", "w");
  const preparation = spawnSync("uv", ["run", "--locked", "--directory", "backend", "python", resolve("scripts/prepare-llama.py")],
    { env, stdio: ["ignore", preparationLog, preparationLog], windowsHide: true });
  if (preparation.status !== 0) throw new Error("Chat engine preparation failed. See logs/dev-engine-preparation.log.");
  launch("uv", ["run", "--directory", "backend", "uvicorn", "macbot.api:app", "--host", "127.0.0.1", "--port", "8765"], "backend");
  await waitFor("http://127.0.0.1:8765/api/health", { Authorization: `Bearer ${token}` });
  if (!backendOnly) {
    if (production) launch(executable, [], "desktop");
    else launch("cargo", ["run", "--manifest-path", "desktop/Cargo.toml"], "desktop");
  }
  console.log(`MacBot is ready. ${backendOnly ? "Local backend started." : "Starting the desktop app; see logs/desktop.log."} Logs: ${resolve("logs")}`);
} catch (error) {
  console.error(error.message);
  stop(1);
}
