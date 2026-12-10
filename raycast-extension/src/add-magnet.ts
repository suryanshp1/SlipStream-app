import { showHUD, LaunchProps, Clipboard } from "@raycast/api";
import { sendSlipstreamCommand } from "./ipc";

export default async function Command(props: LaunchProps<{ arguments: { magnet: string } }>) {
  const target = props.arguments.magnet?.trim() || (await Clipboard.readText())?.trim() || "";
  if (!target.startsWith("magnet:") && !target.endsWith(".torrent") && !target.startsWith("http")) {
    await showHUD("Provide a valid magnet: URI or .torrent URL");
    return;
  }
  await sendSlipstreamCommand({ cmd: "add", target, sequential: false, watch_and_purge: false });
  await showHUD("Added to Slipstream");
}
