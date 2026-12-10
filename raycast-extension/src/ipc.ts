import net from "node:net";
import os from "node:os";
import path from "node:path";

export const IPC_SOCKET_PATH = path.join(
  os.homedir(),
  "Library",
  "Application Support",
  "com.slipstream.app",
  "ipc.sock"
);

export function sendSlipstreamCommand<T = unknown>(payload: Record<string, unknown>): Promise<T> {
  return new Promise((resolve, reject) => {
    const client = net.createConnection(IPC_SOCKET_PATH, () => {
      client.write(JSON.stringify(payload) + "\n");
    });
    let buffer = "";
    client.on("data", (chunk) => {
      buffer += chunk.toString("utf8");
      const nl = buffer.indexOf("\n");
      if (nl !== -1) {
        const line = buffer.slice(0, nl);
        client.end();
        try {
          const parsed = JSON.parse(line);
          if (parsed.ok) resolve(parsed.data as T);
          else reject(new Error(parsed.error || "Slipstream daemon error"));
        } catch (err) {
          reject(err);
        }
      }
    });
    client.on("error", (err) => reject(err));
  });
}
