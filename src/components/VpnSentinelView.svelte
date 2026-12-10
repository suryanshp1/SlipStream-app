<script lang="ts">
  import { ShieldCheck, RefreshCw } from 'lucide-svelte';
  import type { AppSettings, NetworkInterfaceInfo, VpnDiagnostics } from '../lib/types';

  interface Props {
    settings: AppSettings | null;
    interfaces: NetworkInterfaceInfo[];
    vpnDiag: VpnDiagnostics | null;
    vpnTesting: boolean;
    onRunVpnTest: () => void;
    onSetVpnMode: (mode: AppSettings['vpn_mode']) => void;
  }

  let {
    settings,
    interfaces,
    vpnDiag,
    vpnTesting,
    onRunVpnTest,
    onSetVpnMode,
  }: Props = $props();
</script>

<section class="page-pane">
  <div class="page-header">
    <div>
      <h2>VPN Sentinel</h2>
      <p class="muted-note">
        Kernel-enforced <code class="mono">IP_BOUND_IF (25)</code> and <code class="mono">IPV6_BOUND_IF (125)</code>
        socket binding with automatic <code class="mono">utun</code> rebinding and macOS DNS ranking leak detection.
      </p>
    </div>
    <button class="btn btn-primary" onclick={onRunVpnTest} disabled={vpnTesting}>
      <RefreshCw size={13} strokeWidth={2.2} class={vpnTesting ? 'spin' : ''} />
      <span>{vpnTesting ? 'Probing Tunnel…' : 'Verify Tunnel & DNS'}</span>
    </button>
  </div>

  <div class="card-grid">
    <div class="settings-card" data-tour="vpn-policy">
      <h3>Interface Lock Policy</h3>
      <div class="mode-buttons">
        <button
          class="btn"
          class:btn-primary={settings?.vpn_mode === 'off'}
          onclick={() => onSetVpnMode('off')}
        >
          Unlocked (Standard macOS Routing)
        </button>
        <button
          class="btn"
          class:btn-primary={settings?.vpn_mode === 'auto_sentinel'}
          onclick={() => onSetVpnMode('auto_sentinel')}
        >
          Smart Auto-VPN Sentinel (Recommended)
        </button>
      </div>

      <p class="muted-note" style="margin-top: 12px;">
        Or pin manually to a specific kernel network adapter (fail-closed if down):
      </p>
      <div class="iface-chips">
        {#each interfaces.filter((i) => !i.is_loopback) as iface}
          <button
            class="btn btn-sm mono"
            class:btn-primary={typeof settings?.vpn_mode === 'object' && settings?.vpn_mode?.manual?.interface === iface.name}
            onclick={() => onSetVpnMode({ manual: { interface: iface.name } })}
          >
            {#if iface.is_vpn_candidate}
              <ShieldCheck size={12} />
            {/if}
            <span>{iface.name} (#{iface.index}) {iface.ipv4[0] ?? ''}</span>
          </button>
        {/each}
      </div>
    </div>

    {#if vpnDiag}
      <div class="settings-card">
        <h3>Kernel & DNS Diagnostic Report</h3>
        <div class="diag-kv mono">
          <div><span>Shield Verdict</span><strong>{vpnDiag.shield_status.toUpperCase()}</strong></div>
          <div><span>Bound Interface</span><strong>{vpnDiag.bound_interface ?? 'None'} {vpnDiag.bound_if_index ? `(#${vpnDiag.bound_if_index})` : ''}</strong></div>
          <div><span>Tunnel Local IPs</span><span>{vpnDiag.bound_ips.join(', ') || '—'}</span></div>
          <div><span>Default Gateway</span><span>{vpnDiag.default_route_interface ?? '—'}</span></div>
          <div><span>Verified Exit IP</span><strong>{vpnDiag.external_ip ?? 'Blocked / Offline'}</strong></div>
          <div><span>DNS Resolver #1</span><span>{vpnDiag.dns_report.primary_resolver_interface ?? 'System'} ({vpnDiag.dns_report.primary_resolver_nameservers.join(', ') || 'default'})</span></div>
        </div>
        <p class="muted-note" style="margin-top: 10px;">{vpnDiag.detail}</p>
      </div>
    {/if}
  </div>
</section>

<style>
  .page-pane {
    flex: 1;
    overflow-y: auto;
    padding: 20px 24px;
  }

  .page-header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 16px;
    margin-bottom: 18px;
  }

  .page-header h2 {
    font-size: 18px;
    font-weight: 680;
    letter-spacing: -0.02em;
    margin-bottom: 4px;
  }

  .muted-note {
    font-size: 12.5px;
    color: var(--text-secondary);
    line-height: 1.5;
  }

  .card-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(400px, 1fr));
    gap: 14px;
  }

  .settings-card {
    background: var(--bg-panel);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-lg);
    padding: 16px;
    box-shadow: var(--shadow-sm);
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .settings-card h3 {
    font-size: 14px;
    font-weight: 660;
    margin-bottom: 4px;
  }

  .mode-buttons,
  .iface-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 7px;
  }

  .diag-kv {
    display: flex;
    flex-direction: column;
    gap: 7px;
    font-size: 12px;
  }

  .diag-kv > div {
    display: flex;
    justify-content: space-between;
    gap: 12px;
    padding-bottom: 6px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .diag-kv > div span:first-child {
    color: var(--text-muted);
  }

  :global(.spin) {
    animation: spin 0.8s linear infinite;
  }

  @keyframes spin {
    to { transform: rotate(360deg); }
  }
</style>
