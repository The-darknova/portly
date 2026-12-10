import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

function parseCliServerOverrides(): { port?: number; host?: string | boolean } {
  const args = process.argv.slice(2);
  let port: number | undefined;
  let host: string | boolean | undefined;

  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === "--") {
      continue;
    }
    if (arg === "--port" && i + 1 < args.length) {
      const parsed = Number(args[i + 1]);
      if (Number.isInteger(parsed) && parsed > 0) {
        port = parsed;
      }
      i += 1;
    } else if (arg.startsWith("--port=")) {
      const parsed = Number(arg.slice("--port=".length));
      if (Number.isInteger(parsed) && parsed > 0) {
        port = parsed;
      }
    } else if (arg === "--host") {
      const next = args[i + 1];
      if (next && !next.startsWith("-")) {
        host = next;
        i += 1;
      } else {
        host = true;
      }
    } else if (arg.startsWith("--host=")) {
      host = arg.slice("--host=".length);
    }
  }

  return { port, host };
}

const cliOverrides = parseCliServerOverrides();

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: cliOverrides.port ?? 5173,
    strictPort: true,
    ...(cliOverrides.host !== undefined ? { host: cliOverrides.host } : {}),
  },
});
