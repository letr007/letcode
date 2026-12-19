import { Index, createEffect, createMemo, on } from "solid-js";
import { t } from "../i18n";
import { renderMarkdownBlock, splitMarkdownBlocks } from "../markdown";
import { scopedPath } from "../workspace/scope";
import { copyText } from "../clipboard";
import { splitGraphemes } from "./streamText";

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
  try {
    const mermaid = await loadMermaid();
    const { svg } = await mermaid.render(`letcode-mermaid-${version}`, source);
    if (el.dataset.mermaidVersion !== String(version) || !el.isConnected) return;
    el.innerHTML = svg;
  } catch {
    if (el.dataset.mermaidVersion !== String(version) || !el.isConnected) return;
    el.textContent = source;
    el.classList.add("mermaid-error");
  }
}

async function enhanceMermaid(root: HTMLElement): Promise<void> {
  const codes = root.querySelectorAll<HTMLElement>("code.language-mermaid");
  if (codes.length === 0) return;
  await loadMermaid();
  for (const code of Array.from(codes)) {
    const block = code.closest<HTMLElement>(".code-block") ?? code.closest("pre");
    if (!block || !block.isConnected) continue;
    const source = code.textContent ?? "";
    const container = document.createElement("div");
    container.className = "mermaid-block";
    container.dataset.mermaidSource = source;
    block.replaceWith(container);
    void renderMermaidElement(container);
  }
}

function scopeLocalUrls(root: HTMLElement): void {
  for (const el of Array.from(root.querySelectorAll<HTMLElement>("[src], [href]"))) {
    const attr = el.hasAttribute("src") ? "src" : "href";
    const value = el.getAttribute(attr) ?? "";
    if (!value.startsWith("/v1/")) continue;
    const next = scopedPath(value);
    if (next !== value) el.setAttribute(attr, next);
  }
}

function handleCodeCopyClick(e: MouseEvent) {
  const target = e.target as HTMLElement | null;
  const button = target?.closest<HTMLButtonElement>("button[data-copy-code]");
  if (!button) {
    return;
  }
  const codeEl = button.closest(".code-block")?.querySelector("pre code");
  const text = codeEl?.textContent ?? "";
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

function MarkdownSegment(props: { block: string; streaming: boolean }) {
  let containerRef: HTMLDivElement | undefined;
  let prevText: string | undefined;
  let lastRendered: string | undefined;
  let trail: FadeChunk[] = [];

  const html = createMemo(() => renderMarkdownBlock(props.block, t("messages.copy")));

  createEffect(on(html, (rendered) => {
    const el = containerRef;
    if (!el || rendered === lastRendered) return;
    lastRendered = rendered;
    const savedScrolls = Array.from(el.querySelectorAll<HTMLElement>(".code-block pre"), (node) => node.scrollLeft);
    el.innerHTML = rendered;
    if (savedScrolls.length > 0) {
      el.querySelectorAll<HTMLElement>(".code-block pre").forEach((node, index) => {
        if (savedScrolls[index]) node.scrollLeft = savedScrolls[index];
      });
    }
    scopeLocalUrls(el);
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
      onClick={handleCodeCopyClick}
    />
  );
}

export function MarkdownBlock(props: MarkdownBlockProps) {
  const blocks = createMemo(() => splitMarkdownBlocks(props.content));

  return (
    <div class="space-y-2.5">
      <Index each={blocks()}>
        {(block, index) => (
          <MarkdownSegment
            block={block()}
            streaming={!!props.streaming && index === blocks().length - 1}
          />
        )}
      </Index>
    </div>
  );
}
