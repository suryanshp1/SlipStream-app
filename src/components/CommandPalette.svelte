<script lang="ts">
  import { onMount } from 'svelte';
  import { Search } from 'lucide-svelte';

  export interface PaletteCommand {
    label: string;
    hint: string;
    run: () => void;
  }

  interface Props {
    paletteQuery: string;
    commands: PaletteCommand[];
    onClose: () => void;
  }

  let { paletteQuery = $bindable(), commands, onClose }: Props = $props();
  let inputEl = $state<HTMLInputElement | null>(null);

  onMount(() => {
    inputEl?.focus();
  });
</script>

<div class="modal-backdrop" role="presentation" onclick={onClose}>
  <div class="palette-card" role="dialog" aria-label="Command Palette" tabindex="-1" onclick={(e) => e.stopPropagation()} onkeydown={() => {}}>
    <div class="palette-search-row">
      <Search size={15} class="palette-icon" />
      <input
        bind:this={inputEl}
        class="palette-input"
        placeholder="Type a command…"
        bind:value={paletteQuery}
      />
    </div>
    <div class="palette-list">
      {#each commands as cmd}
        <button
          class="palette-item"
          onclick={() => {
            onClose();
            cmd.run();
          }}
        >
          <span>{cmd.label}</span>
          <span class="badge mono">{cmd.hint}</span>
        </button>
      {:else}
        <div class="palette-empty">No matching commands</div>
      {/each}
    </div>
  </div>
</div>

<style>
  .palette-card {
    width: 540px;
    max-width: 92vw;
    background: var(--bg-panel);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-modal);
    overflow: hidden;
    animation: modalPop 140ms cubic-bezier(0.16, 1, 0.3, 1);
  }

  .palette-search-row {
    display: flex;
    align-items: center;
    padding: 0 14px;
    gap: 10px;
    border-bottom: 1px solid var(--border-subtle);
  }

  :global(.palette-icon) {
    color: var(--text-muted);
    flex-shrink: 0;
  }

  .palette-input {
    width: 100%;
    padding: 13px 0;
    border: none;
    background: transparent;
    color: var(--text-primary);
    font-size: 14px;
    outline: none;
  }

  .palette-list {
    max-height: 330px;
    overflow-y: auto;
    padding: 6px;
  }

  .palette-item {
    width: 100%;
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 8px 10px;
    border-radius: 7px;
    font-size: 12.5px;
    text-align: left;
    transition: background 90ms ease;
  }

  .palette-item:hover {
    background: var(--bg-selected);
    color: var(--accent-cyan);
  }

  .palette-empty {
    padding: 18px;
    text-align: center;
    font-size: 12.5px;
    color: var(--text-muted);
  }
</style>
