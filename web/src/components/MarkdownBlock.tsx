import { Index, Show, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { t } from "../i18n";
import { renderMarkdownBlock, splitMarkdownBlocks } from "../markdown";
import { scopedPath } from "../workspace/scope";
import { scopedImageSet, workspaceImageUrl } from "../workspace/image";
import { copyText } from "../clipboard";
import { splitGraphemes } from "./streamText";
import { useModalExit } from "./useModalExit";

interface MarkdownBlockProps {
  content: string;
  streaming?: boolean;
}

type MermaidApi = typeof import("mermaid").default;

let mermaidPromise: Promise<MermaidApi> | null = null;
let mermaidRenderCount = 0;
let mermaidThemeObserver: MutationObserver | null = null;

function mermaidTheme(): "dark" | "neutral" {
  return document.documentElement.dataset.theme === "light" ? "neutral" : "dark";
}

function configureMermaid(mermaid: MermaidApi): void {
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    theme: mermaidTheme(),
    fontFamily: "inherit",
  });
}

function watchMermaidTheme(): void {
  if (mermaidThemeObserver) return;
  mermaidThemeObserver = new MutationObserver(() => {
    void mermaidPromise?.then((mermaid) => {
      configureMermaid(mermaid);
      document
        .querySelectorAll<HTMLElement>(".mermaid-block[data-mermaid-source]")
        .forEach((el) => void renderMermaidElement(el));
    });
  });
  mermaidThemeObserver.observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["data-theme"],
  });
}

function loadMermaid(): Promise<MermaidApi> {
  if (!mermaidPromise) {
    mermaidPromise = import("mermaid").then((mod) => {
      const mermaid = mod.default;
      configureMermaid(mermaid);
      watchMermaidTheme();
      return mermaid;
    });
  }
  return mermaidPromise;
}

async function renderMermaidElement(el: HTMLElement): Promise<void> {
  const source = el.dataset.mermaidSource ?? "";
  if (!source) return;
  const version = ++mermaidRenderCount;
  el.dataset.mermaidVersion = String(version);
  el.classList.remove("mermaid-error");
  try {
    const mermaid = await loadMermaid();
    const { svg } = await mermaid.render(`letcode-mermaid-${version}`, source);
    if (el.dataset.mermaidVersion !== String(version) || !el.isConnected) return;
    el.innerHTML = svg;
  } catch {
    if (el.dataset.mermaidVersion !== String(version) || !el.isConnected) return;
    el.textContent = "";
    const note = document.createElement("div");
    note.className = "mb-2 font-sans text-meta font-medium text-[var(--danger)]";
    note.textContent = t("messages.mermaidError");
    const pre = document.createElement("pre");
    pre.className = "m-0 whitespace-pre-wrap break-words";
    pre.textContent = source;
    el.append(note, pre);
    el.classList.add("mermaid-error");
  }
}

async function enhanceMermaid(root: HTMLElement): Promise<void> {
  const codes = root.querySelectorAll<HTMLElement>("code.language-mermaid");
  if (codes.length === 0) return;
  await loadMermaid();
  for (const code of Array.from(codes)) {
    const pre = code.closest("pre");
    const block = code.closest<HTMLElement>(".code-block");
    if (!pre || !pre.isConnected) continue;
    const source = code.textContent ?? "";
    const container = document.createElement("div");
    container.className = "mermaid-block";
    container.dataset.mermaidSource = source;
    if (block) {
      const header = block.querySelector(".code-block-header");
      if (header && !header.querySelector("[data-expand-mermaid]")) {
        const actions = document.createElement("div");
        actions.className = "flex items-center gap-2";
        const expandBtn = document.createElement("button");
        expandBtn.type = "button";
        expandBtn.className = "code-copy-btn";
        expandBtn.dataset.expandMermaid = "1";
        expandBtn.textContent = t("messages.expandDiagram");
        const copyBtn = header.querySelector("button[data-copy-code]");
        actions.append(expandBtn);
        if (copyBtn) actions.append(copyBtn);
        header.append(actions);
      }
      pre.replaceWith(container);
    } else {
      pre.replaceWith(container);
    }
    void renderMermaidElement(container);
  }
}

interface ImagePreview {
  src: string;
  alt: string;
}

export function followMarkdownImages(container: HTMLElement, pinned: () => boolean) {
  const onLoad = (event: Event) => {
    if (event.target instanceof HTMLImageElement && event.target.closest(".markdown-body") && pinned()) {
      container.scrollTop = container.scrollHeight;
    }
  };
  container.addEventListener("load", onLoad, true);
  onCleanup(() => container.removeEventListener("load", onLoad, true));
}

function scopeLocalUrls(root: DocumentFragment, preview: (image: ImagePreview) => void): void {
  for (const el of root.querySelectorAll("img[srcset], picture > source[srcset]")) {
    el.setAttribute("srcset", scopedImageSet(el.getAttribute("srcset")!));
  }
  for (const node of root.querySelectorAll("[src], [href]")) {
    const attr = node.hasAttribute("src") ? "src" : "href";
    const value = node.getAttribute(attr)!;
    if (value.startsWith("/v1/")) {
      node.setAttribute(attr, scopedPath(value));
      continue;
    }
    const src = workspaceImageUrl(value);
    if (!src) continue;
    if (node instanceof HTMLAnchorElement) {
      node.href = src;
      node.addEventListener("click", (event) => {
        if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        preview({ src, alt: node.textContent || value });
      });
    } else if (node instanceof HTMLImageElement) {
      node.loading = "lazy";
      node.src = src;
      const alt = node.alt || value;
      let target: HTMLElement = node.closest("picture") ?? node;
      if (!target.closest("a,button")) {
        const button = document.createElement("button");
        button.type = "button";
        button.className = "markdown-image";
        button.setAttribute("aria-label", `${t("messages.imagePreview")} · ${alt}`);
        button.addEventListener("click", () => preview({ src: node.currentSrc || src, alt }));
        target.replaceWith(button);
        button.append(target);
        target = button;
      }
      node.addEventListener("error", () => {
        const note = document.createElement("span");
        note.className = "text-ui text-[var(--text-muted)]";
        note.textContent = `${t("messages.imageUnavailable")} · ${alt}`;
        note.title = value;
        target.replaceWith(note);
      }, { once: true });
    }
  }
}

function ImageDialog(props: { image: ImagePreview; onClose: () => void }) {
  let dialog!: HTMLDialogElement;
  const [unavailable, setUnavailable] = createSignal(false);
  onMount(() => dialog.showModal());
  return (
    <dialog
      ref={dialog}
      aria-label={t("messages.imagePreview")}
      class="m-auto max-h-[94dvh] max-w-[94vw] rounded-xl bg-[var(--bg-elevated)] text-[var(--text-primary)] shadow-[var(--shadow-elevated)] backdrop:bg-black/75"
      on:keydown={(event) => { if (event.key === "Escape") event.stopPropagation(); }}
      onClose={props.onClose}
      onClick={(event) => { if (event.target === dialog) dialog.close(); }}
    >
      <div class="flex items-center justify-between gap-2 px-2 py-1">
        <span class="min-w-0 truncate pl-2 text-ui">{props.image.alt}</span>
        <button type="button" onClick={() => dialog.close()} aria-label={t("settings.close")}
          class="press-scale grid size-[var(--control-height)] shrink-0 place-items-center rounded-lg hover:bg-[var(--bg-surface-hover)]">
          <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" class="size-5" aria-hidden="true">
            <path stroke-linecap="round" d="M5 5l10 10M15 5 5 15" />
          </svg>
        </button>
      </div>
      <Show when={!unavailable()} fallback={
        <p class="px-4 pb-4 text-ui text-[var(--text-muted)]">{t("messages.imageUnavailable")}</p>
      }>
        <img src={props.image.src} alt={props.image.alt} onError={() => setUnavailable(true)}
          class="mx-auto max-h-[calc(94dvh-4rem)] max-w-full object-contain" />
      </Show>
    </dialog>
  );
}

function handleCodeCopyClick(e: MouseEvent, onExpandMermaid: (svg: string) => void) {
  const target = e.target as HTMLElement | null;
  const expandBtn = target?.closest<HTMLButtonElement>("button[data-expand-mermaid]");
  if (expandBtn) {
    const svg = expandBtn.closest(".code-block")?.querySelector(".mermaid-block svg");
    if (svg) {
      onExpandMermaid(svg.outerHTML);
    }
    return;
  }
  const button = target?.closest<HTMLButtonElement>("button[data-copy-code]");
  if (!button) {
    return;
  }
  const block = button.closest(".code-block");
  const codeEl = block?.querySelector("pre code");
  const mermaidEl = block?.querySelector<HTMLElement>(".mermaid-block[data-mermaid-source]");
  const text = codeEl?.textContent ?? mermaidEl?.dataset.mermaidSource ?? "";
  if (!text) {
    return;
  }
  void copyText(text).then((copied) => {
    if (!copied) return;
    const prev = t("messages.copy");
    button.textContent = t("messages.copied");
    button.dataset.copied = "true";
    window.setTimeout(() => {
      button.textContent = prev;
      delete button.dataset.copied;
    }, 1600);
  });
}

const FADE_WINDOW_MS = 240;
const FADE_GROUP_SIZE = 4;
const MAX_FADE_CHARS = 256;

interface FadeChunk {
  count: number;
  at: number;
}

function textNodesOf(root: HTMLElement): Text[] {
  const nodes: Text[] = [];
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode(node) {
      const parent = node.parentElement;
      if (!parent || !node.nodeValue) return NodeFilter.FILTER_REJECT;
      if (parent === root && !node.nodeValue.trim()) return NodeFilter.FILTER_REJECT;
      if (parent.closest(".katex, button")) return NodeFilter.FILTER_REJECT;
      return NodeFilter.FILTER_ACCEPT;
    },
  });
  let current = walker.nextNode();
  while (current) {
    nodes.push(current as Text);
    current = walker.nextNode();
  }
  return nodes;
}

function fadeDelays(trail: FadeChunk[], now: number): number[] {
  const delays: number[] = [];
  for (const chunk of trail) {
    const delay = -Math.max(0, now - chunk.at);
    for (let index = 0; index < chunk.count; index += 1) {
      delays.push(delay);
    }
  }
  return delays;
}

function wrapTail(node: Text, take: number, delays: number[]): void {
  const value = node.nodeValue ?? "";
  if (take <= 0 || !value) return;

  const keepLen = value.length - take;
  let cut = 0;
  for (const segment of splitGraphemes(value)) {
    if (cut + segment.length > keepLen) break;
    cut += segment.length;
  }

  const prefix = value.slice(0, cut);
  const suffix = value.slice(cut);
  const extra = suffix.length - take;
  const frag = document.createDocumentFragment();
  if (prefix) {
    frag.appendChild(document.createTextNode(prefix));
  }

  let offset = 0;
  let group: string[] = [];
  let groupDelay = 0;
  const flush = () => {
    if (group.length === 0) return;
    const span = document.createElement("span");
    span.className = "stream-token-fade";
    if (groupDelay !== 0) {
      span.style.animationDelay = `${groupDelay}ms`;
    }
    span.textContent = group.join("");
    frag.appendChild(span);
    group = [];
  };

  for (const segment of splitGraphemes(suffix)) {
    if (group.length === 0) {
      groupDelay = offset < extra ? 0 : (delays[offset - extra] ?? 0);
    }
    group.push(segment);
    offset += segment.length;
    if (group.length >= FADE_GROUP_SIZE) {
      flush();
    }
  }
  flush();
  node.parentNode?.replaceChild(frag, node);
}

function applyTailFade(root: HTMLElement, trail: FadeChunk[], now: number): void {
  const delays = fadeDelays(trail, now);
  if (delays.length === 0) return;
  let remaining = Math.min(delays.length, MAX_FADE_CHARS);
  const start = delays.length - remaining;
  const nodes = textNodesOf(root);
  let nodeIndex = nodes.length - 1;

  while (remaining > 0 && nodeIndex >= 0) {
    const node = nodes[nodeIndex];
    const value = node.nodeValue ?? "";
    if (!value) {
      nodeIndex -= 1;
      continue;
    }
    const take = Math.min(value.length, remaining);
    const delayStart = start + remaining - take;
    wrapTail(node, take, delays.slice(delayStart, delayStart + take));
    remaining -= take;
    nodeIndex -= 1;
  }
}

function MarkdownSegment(props: {
  block: string;
  streaming: boolean;
  onExpandMermaid: (svg: string) => void;
  onPreviewImage: (image: ImagePreview) => void;
}) {
  let containerRef: HTMLDivElement | undefined;
  let prevText: string | undefined;
  let trail: FadeChunk[] = [];

  const html = createMemo(() => renderMarkdownBlock(props.block, t("messages.copy")));

  createEffect(on(html, (rendered) => {
    const el = containerRef;
    if (!el) return;
    const savedScrolls = Array.from(el.querySelectorAll<HTMLElement>(".code-block pre"), (node) => node.scrollLeft);
    scopeLocalUrls(rendered, props.onPreviewImage);
    el.replaceChildren(rendered);
    if (savedScrolls.length > 0) {
      el.querySelectorAll<HTMLElement>(".code-block pre").forEach((node, index) => {
        if (savedScrolls[index]) node.scrollLeft = savedScrolls[index];
      });
    }
    const nextText = textNodesOf(el).map((node) => node.nodeValue ?? "").join("");
    if (prevText === undefined || !props.streaming) {
      prevText = nextText;
      trail = [];
      return;
    }
    const now = performance.now();
    let added = 0;
    if (nextText.startsWith(prevText)) {
      added = nextText.length - prevText.length;
    } else if (prevText.startsWith(nextText)) {
      trail = [];
    } else {
      let common = 0;
      const limit = Math.min(prevText.length, nextText.length);
      while (common < limit && prevText[common] === nextText[common]) {
        common += 1;
      }
      added = nextText.length - common;
      trail = [];
    }
    prevText = nextText;
    if (added > 0) {
      trail.push({ count: added, at: now });
    }
    trail = trail.filter((chunk) => now - chunk.at <= FADE_WINDOW_MS);
    if (trail.length > 0) {
      applyTailFade(el, trail, now);
    }
  }));

  createEffect(() => {
    html();
    if (!props.streaming && containerRef) void enhanceMermaid(containerRef);
  });

  return (
    <div
      ref={containerRef}
      class="markdown-body"
      onClick={(e) => handleCodeCopyClick(e, props.onExpandMermaid)}
    />
  );
}

export function MarkdownBlock(props: MarkdownBlockProps) {
  const blocks = createMemo(() => splitMarkdownBlocks(props.content));
  const [preview, setPreview] = createSignal<ImagePreview | null>(null);
  const [mermaidLightboxSvg, setMermaidLightboxSvg] = createSignal<string | null>(null);
  const [renderedLightboxSvg, setRenderedLightboxSvg] = createSignal("");
  const lightboxExit = useModalExit(() => mermaidLightboxSvg() !== null);

  createEffect(() => {
    const svg = mermaidLightboxSvg();
    if (svg) setRenderedLightboxSvg(svg);
  });

  createEffect(() => {
    if (!mermaidLightboxSvg()) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        setMermaidLightboxSvg(null);
      }
    };
    document.addEventListener("keydown", onKeyDown);
    onCleanup(() => document.removeEventListener("keydown", onKeyDown));
  });

  return (
    <div class="space-y-3">
      <Index each={blocks()}>
        {(block, index) => (
          <MarkdownSegment
            block={block()}
            streaming={!!props.streaming && index === blocks().length - 1}
            onExpandMermaid={setMermaidLightboxSvg}
            onPreviewImage={setPreview}
          />
        )}
      </Index>
      <Show when={preview()}>
        {(image) => <Portal><ImageDialog image={image()} onClose={() => setPreview(null)} /></Portal>}
      </Show>
      <Show when={lightboxExit.mounted()}>
        <Portal>
          <div
            role="dialog"
            aria-modal="true"
            aria-label="Mermaid"
            onClick={(e) => {
              if (e.target === e.currentTarget) setMermaidLightboxSvg(null);
            }}
            class={`${lightboxExit.closing() ? "anim-backdrop-out" : "anim-backdrop"} fixed inset-0 z-[75] flex items-center justify-center bg-black/75 p-4 backdrop-blur-[2px] sm:p-8`}
          >
            <div class={`${lightboxExit.closing() ? "anim-modal-out" : "anim-modal"} relative flex max-h-[90dvh] max-w-[94vw] flex-col overflow-hidden rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-elevated)] shadow-[var(--shadow-elevated)]`}>
              <div class="flex items-center justify-end border-b border-[var(--border-subtle)] px-3 py-2">
                <button
                  type="button"
                  onClick={() => setMermaidLightboxSvg(null)}
                  aria-label={t("settings.close")}
                  class="press-scale flex size-[var(--control-height)] items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                >
                  <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
                    <path d="M6.28 5.22a.75.75 0 0 0-1.06 1.06L8.94 10l-3.72 3.72a.75.75 0 1 0 1.06 1.06L10 11.06l3.72 3.72a.75.75 0 1 0 1.06-1.06L11.06 10l3.72-3.72a.75.75 0 0 0-1.06-1.06L10 8.94 6.28 5.22Z" />
                  </svg>
                </button>
              </div>
              <div
                class="mermaid-lightbox-body overflow-auto p-6"
                innerHTML={renderedLightboxSvg()}
              />
            </div>
          </div>
        </Portal>
      </Show>
    </div>
  );
}
