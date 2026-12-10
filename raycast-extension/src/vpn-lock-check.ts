import { showHUD } from "@raycast/api";
import { sendSlipstreamCommand } from "./ipc";

export default async function Command() {
  const diag = await sendSlipstreamCommand<{
    shield_status: string;
    bound_interface?: string;
    detail: string;
  }>({ cmd: "vpn_status" });
  const badge =
    diag.shield_status === "locked_verified"
      ? `🟢 Locked (${diag.bound_interface})`
      : diag.shield_status === "halted_blocked"
      ? "🔴 Fail-Closed Kill Switch Active (0 B/s)"
      : `⚪ ${diag.shield_status}`;
  await showHUD(`Slipstream VPN: ${badge}`);
}
