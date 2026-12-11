<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { ArrowLeft, ArrowRight, Check, Copy, Sparkles, X } from 'lucide-svelte';
  import type { TourPlacement, TourStep } from '../lib/tour';

  interface RectBox {
    top: number;
    left: number;
    width: number;
    height: number;
  }

  interface Props {
    steps: TourStep[];
    currentStepIndex: number;
    onGoToStep: (index: number) => void;
    onFinish: () => void;
    onSkip: () => void;
  }

  let {
    steps,
    currentStepIndex,
    onGoToStep,
    onFinish,
    onSkip,
  }: Props = $props();

  const SPOTLIGHT_PAD = 8;
  const CARD_GAP = 14;
  const VIEWPORT_MARGIN = 16;
  const DEFAULT_CARD_WIDTH = 392;
  const DEFAULT_CARD_HEIGHT = 270;

  let viewportWidth = $state(typeof window !== 'undefined' ? window.innerWidth : 1220);
  let viewportHeight = $state(typeof window !== 'undefined' ? window.innerHeight : 780);
  let targetRect = $state<RectBox | null>(null);
  let cardWidth = $state(DEFAULT_CARD_WIDTH);
  let cardHeight = $state(DEFAULT_CARD_HEIGHT);
  let primaryBtnEl = $state<HTMLButtonElement | null>(null);
  let copiedSnippet = $state(false);

  async function copySnippet(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copiedSnippet = true;
      setTimeout(() => {
        copiedSnippet = false;
      }, 1600);
    } catch {
      // Ignore clipboard permission errors
    }
  }

  let step = $derived(steps[currentStepIndex] ?? steps[0]);
  let isFirst = $derived(currentStepIndex === 0);
  let isLast = $derived(currentStepIndex === steps.length - 1);

  let spotlightBox = $derived.by((): RectBox | null => {
    if (!targetRect) return null;
    const left = Math.max(4, targetRect.left - SPOTLIGHT_PAD);
    const top = Math.max(4, targetRect.top - SPOTLIGHT_PAD);
    const right = Math.min(viewportWidth - 4, targetRect.left + targetRect.width + SPOTLIGHT_PAD);
    const bottom = Math.min(viewportHeight - 4, targetRect.top + targetRect.height + SPOTLIGHT_PAD);
    return {
      left,
      top,
      width: Math.max(24, right - left),
      height: Math.max(24, bottom - top),
    };
  });

  function clamp(val: number, min: number, max: number): number {
    if (max < min) return min;
    return Math.min(Math.max(val, min), max);
  }

  let cardStyle = $derived.by(() => {
    const w = Math.min(cardWidth || DEFAULT_CARD_WIDTH, viewportWidth - VIEWPORT_MARGIN * 2);
    const h = Math.min(cardHeight || DEFAULT_CARD_HEIGHT, viewportHeight - VIEWPORT_MARGIN * 2);

    if (!spotlightBox || step.preferredPlacement === 'center') {
      const left = Math.round((viewportWidth - w) / 2);
      const top = Math.round((viewportHeight - h) / 2);
      return `left: ${left}px; top: ${top}px;`;
    }

    const s = spotlightBox;
    const sRight = s.left + s.width;
    const sBottom = s.top + s.height;
    const sCenterX = s.left + s.width / 2;
    const sCenterY = s.top + s.height / 2;

    const spaceBelow = viewportHeight - sBottom - VIEWPORT_MARGIN;
    const spaceAbove = s.top - VIEWPORT_MARGIN;
    const spaceRight = viewportWidth - sRight - VIEWPORT_MARGIN;
    const spaceLeft = s.left - VIEWPORT_MARGIN;

    const fits: Record<Exclude<TourPlacement, 'center'>, boolean> = {
      bottom: spaceBelow >= h + CARD_GAP,
      top: spaceAbove >= h + CARD_GAP,
      right: spaceRight >= w + CARD_GAP,
      left: spaceLeft >= w + CARD_GAP,
    };

    const order: Exclude<TourPlacement, 'center'>[] = [
      step.preferredPlacement,
      'bottom',
      'right',
      'top',
      'left',
    ];

    let chosen: Exclude<TourPlacement, 'center'> | null = null;
    for (const candidate of order) {
      if (fits[candidate]) {
        chosen = candidate;
        break;
      }
    }

    let left = 0;
    let top = 0;

    if (chosen === 'bottom') {
      top = sBottom + CARD_GAP;
      left = sCenterX - w / 2;
    } else if (chosen === 'top') {
      top = s.top - h - CARD_GAP;
      left = sCenterX - w / 2;
    } else if (chosen === 'right') {
      left = sRight + CARD_GAP;
      top = sCenterY - h / 2;
    } else if (chosen === 'left') {
      left = s.left - w - CARD_GAP;
      top = sCenterY - h / 2;
    } else {
      // Target occupies a large area (e.g. Search Deck or VPN Policy on compact windows):
      // anchor cleanly in the bottom-right corner with breathing room.
      left = viewportWidth - w - VIEWPORT_MARGIN;
      top = viewportHeight - h - VIEWPORT_MARGIN;
    }

    left = Math.round(clamp(left, VIEWPORT_MARGIN, viewportWidth - w - VIEWPORT_MARGIN));
    top = Math.round(clamp(top, VIEWPORT_MARGIN, viewportHeight - h - VIEWPORT_MARGIN));
    return `left: ${left}px; top: ${top}px;`;
  });

  function measureTarget() {
    viewportWidth = window.innerWidth;
    viewportHeight = window.innerHeight;

    if (!step.targetSelector) {
      targetRect = null;
      return;
    }

    const el = document.querySelector(step.targetSelector) as HTMLElement | null;
    if (!el) {
      targetRect = null;
      return;
    }

    const r = el.getBoundingClientRect();
    if (r.width === 0 && r.height === 0) {
      targetRect = null;
      return;
    }

    targetRect = {
      top: r.top,
      left: r.left,
      width: r.width,
      height: r.height,
    };
  }

  $effect(() => {
    // Re-measure whenever the active step changes (including after view switches)
    const _idx = currentStepIndex;
    const sel = step.targetSelector;
    copiedSnippet = false;
    let cancelled = false;
    let settleTimer: ReturnType<typeof setTimeout> | undefined;

    (async () => {
      await tick();
      if (cancelled) return;
      if (sel) {
        const el = document.querySelector(sel) as HTMLElement | null;
        el?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
      }
      requestAnimationFrame(() => {
        if (!cancelled) measureTarget();
      });
      settleTimer = setTimeout(() => {
        if (!cancelled) measureTarget();
      }, 90);
    })();

    return () => {
      cancelled = true;
      if (settleTimer !== undefined) clearTimeout(settleTimer);
    };
  });

  onMount(() => {
    measureTarget();
    primaryBtnEl?.focus();

    const onResize = () => measureTarget();
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onSkip();
      } else if (e.key === 'ArrowRight') {
        e.preventDefault();
        e.stopPropagation();
        if (isLast) onFinish();
        else onGoToStep(currentStepIndex + 1);
      } else if (e.key === 'ArrowLeft') {
        e.preventDefault();
        e.stopPropagation();
        if (!isFirst) onGoToStep(currentStepIndex - 1);
      }
    };

    const observer = new ResizeObserver(() => measureTarget());
    observer.observe(document.body);
    window.addEventListener('resize', onResize);
    window.addEventListener('keydown', onKeyDown, true);

    return () => {
      observer.disconnect();
      window.removeEventListener('resize', onResize);
      window.removeEventListener('keydown', onKeyDown, true);
    };
  });
</script>

<div
  class="tour-layer"
  role="dialog"
  aria-modal="true"
  aria-labelledby="tour-step-title"
>
  <svg
    class="tour-scrim"
    width={viewportWidth}
    height={viewportHeight}
    viewBox="0 0 {viewportWidth} {viewportHeight}"
    aria-hidden="true"
  >
    <defs>
      <mask id="slipstream-tour-mask">
        <rect x="0" y="0" width={viewportWidth} height={viewportHeight} fill="white" />
        {#if spotlightBox}
          <rect
            x={spotlightBox.left}
            y={spotlightBox.top}
            width={spotlightBox.width}
            height={spotlightBox.height}
            rx="10"
            ry="10"
            fill="black"
          />
        {/if}
      </mask>
    </defs>
    <rect
      x="0"
      y="0"
      width={viewportWidth}
      height={viewportHeight}
      fill="rgba(6, 10, 18, 0.64)"
      mask="url(#slipstream-tour-mask)"
    />
  </svg>

  {#if spotlightBox}
    <div
      class="spotlight-ring"
      style="left: {spotlightBox.left}px; top: {spotlightBox.top}px; width: {spotlightBox.width}px; height: {spotlightBox.height}px;"
      aria-hidden="true"
    ></div>
  {/if}

  <div
    class="tour-card"
    class:is-welcome={!spotlightBox}
    style={cardStyle}
    bind:clientWidth={cardWidth}
    bind:clientHeight={cardHeight}
  >
    <div class="tour-card-top">
      <span class="tour-eyebrow">
        <Sparkles size={12} strokeWidth={2.2} />
        <span>GUIDED TOUR · {currentStepIndex + 1} / {steps.length}</span>
      </span>
      <button
        type="button"
        class="btn btn-ghost btn-icon btn-sm"
        title="Dismiss tour (Esc)"
        aria-label="Close guided tour"
        onclick={onSkip}
      >
        <X size={14} />
      </button>
    </div>

    <h2 id="tour-step-title" class="tour-title">{step.title}</h2>
    <p class="tour-description">{step.description}</p>

    {#if step.shortcuts && step.shortcuts.length > 0}
      <div class="shortcut-grid">
        {#each step.shortcuts as sc}
          <div class="shortcut-chip">
            <kbd class="mono">{sc.keys}</kbd>
            <span>{sc.label}</span>
          </div>
        {/each}
      </div>
    {/if}

    {#if step.codeSnippet}
      <div class="tour-code-box">
        <div class="tour-code-head">
          <span>{step.codeSnippet.label}</span>
          <button
            type="button"
            class="btn btn-ghost btn-sm"
            onclick={() => copySnippet(step.codeSnippet!.code)}
          >
            {#if copiedSnippet}
              <Check size={11} strokeWidth={2.3} />
              <span>Copied</span>
            {:else}
              <Copy size={11} strokeWidth={2} />
              <span>Copy</span>
            {/if}
          </button>
        </div>
        <code class="tour-code mono">{step.codeSnippet.code}</code>
      </div>
    {/if}

    {#if step.tip}
      <div class="tour-tip">{step.tip}</div>
    {/if}

    <div class="tour-footer">
      <div class="step-dots" aria-label="Tour steps">
        {#each steps as s, idx}
          <button
            type="button"
            class="step-dot"
            class:active={idx === currentStepIndex}
            class:visited={idx < currentStepIndex}
            title={`${idx + 1}. ${s.title}`}
            aria-label={`Go to step ${idx + 1}: ${s.title}`}
            aria-current={idx === currentStepIndex ? 'step' : undefined}
            onclick={() => onGoToStep(idx)}
          ></button>
        {/each}
      </div>

      <div class="tour-actions">
        {#if !isFirst}
          <button
            type="button"
            class="btn btn-sm"
            onclick={() => onGoToStep(currentStepIndex - 1)}
          >
            <ArrowLeft size={12} strokeWidth={2.2} />
            <span>Back</span>
          </button>
        {:else}
          <button type="button" class="btn btn-ghost btn-sm" onclick={onSkip}>
            Skip
          </button>
        {/if}

        <button
          bind:this={primaryBtnEl}
          type="button"
          class="btn btn-primary btn-sm"
          onclick={() => {
            if (isLast) onFinish();
            else onGoToStep(currentStepIndex + 1);
          }}
        >
          {#if isFirst}
            <span>Start Tour</span>
            <ArrowRight size={12} strokeWidth={2.2} />
          {:else if isLast}
            <Check size={12} strokeWidth={2.4} />
            <span>Finish</span>
          {:else}
            <span>Next</span>
            <ArrowRight size={12} strokeWidth={2.2} />
          {/if}
        </button>
      </div>
    </div>
  </div>
</div>

<style>
  .tour-layer {
    position: fixed;
    inset: 0;
    z-index: 55;
    pointer-events: auto;
  }

  .tour-scrim {
    position: fixed;
    inset: 0;
    width: 100%;
    height: 100%;
    display: block;
    pointer-events: auto;
  }

  .spotlight-ring {
    position: fixed;
    border-radius: 10px;
    border: 2px solid var(--accent-cyan);
    box-shadow:
      0 0 0 4px var(--accent-cyan-soft),
      0 10px 30px rgba(0, 0, 0, 0.35);
    pointer-events: none;
    transition:
      left 180ms cubic-bezier(0.16, 1, 0.3, 1),
      top 180ms cubic-bezier(0.16, 1, 0.3, 1),
      width 180ms cubic-bezier(0.16, 1, 0.3, 1),
      height 180ms cubic-bezier(0.16, 1, 0.3, 1);
  }

  .tour-card {
    position: fixed;
    width: 392px;
    max-width: calc(100vw - 32px);
    background: var(--bg-panel);
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-modal);
    padding: 16px 18px 14px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    transition:
      left 180ms cubic-bezier(0.16, 1, 0.3, 1),
      top 180ms cubic-bezier(0.16, 1, 0.3, 1);
    animation: modalPop 160ms cubic-bezier(0.16, 1, 0.3, 1);
  }

  .tour-card.is-welcome {
    width: 430px;
  }

  .tour-card-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }

  .tour-eyebrow {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 10.5px;
    font-weight: 700;
    letter-spacing: 0.06em;
    color: var(--accent-cyan);
  }

  .tour-title {
    font-size: 16px;
    font-weight: 700;
    letter-spacing: -0.02em;
    color: var(--text-primary);
    line-height: 1.25;
  }

  .tour-description {
    font-size: 12.5px;
    color: var(--text-secondary);
    line-height: 1.5;
  }

  .shortcut-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px;
    margin-top: 2px;
  }

  .shortcut-chip {
    display: flex;
    align-items: center;
    gap: 7px;
    padding: 6px 8px;
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    border: 1px solid var(--border-subtle);
    font-size: 11.5px;
    color: var(--text-secondary);
  }

  .shortcut-chip kbd {
    padding: 1px 5px;
    border-radius: 4px;
    background: var(--bg-panel-elevated);
    border: 1px solid var(--border-strong);
    color: var(--text-primary);
    font-size: 10.5px;
    font-weight: 600;
    flex-shrink: 0;
  }

  .tour-tip {
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    background: var(--accent-cyan-soft);
    color: var(--text-primary);
    font-size: 11.5px;
    line-height: 1.42;
    border-left: 2.5px solid var(--accent-cyan);
  }

  .tour-code-box {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    padding: 7px 9px;
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .tour-code-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: 10.5px;
    font-weight: 640;
    color: var(--text-muted);
  }

  .tour-code {
    font-size: 10.5px;
    line-height: 1.45;
    color: var(--text-primary);
    white-space: pre-wrap;
    word-break: break-all;
    user-select: text;
  }

  .tour-footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin-top: 4px;
    padding-top: 10px;
    border-top: 1px solid var(--border-subtle);
  }

  .step-dots {
    display: flex;
    align-items: center;
    gap: 5px;
  }

  .step-dot {
    width: 7px;
    height: 7px;
    border-radius: 999px;
    background: var(--border-strong);
    transition: width 140ms ease, background 140ms ease;
  }

  .step-dot:hover {
    background: var(--text-muted);
  }

  .step-dot.visited {
    background: var(--accent-cyan-soft);
    border: 1px solid var(--accent-cyan);
  }

  .step-dot.active {
    width: 18px;
    background: var(--accent-cyan);
  }

  .tour-actions {
    display: flex;
    align-items: center;
    gap: 6px;
  }
</style>
