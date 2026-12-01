import { For, Index, Show, createEffect, createMemo } from "solid-js";
import { t } from "../i18n";
import { renderMarkdownBlock, splitMarkdownBlocks } from "../markdown";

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
  void navigator.clipboard?.writeText(text).then(() => {
    const prev = t("messages.copy");
    button.textContent = t("messages.copied");
    button.dataset.copied = "true";
    window.setTimeout(() => {
      button.textContent = prev;
      delete button.dataset.copied;
    }, 1600);
  });
}

function applyTailFade(root: HTMLElement, addedChars: number): void {
  if (addedChars <= 0) return;
  const textNodes: Text[] = [];
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode(node) {
      const parent = node.parentElement;
      if (!parent || !node.nodeValue) return NodeFilter.FILTER_REJECT;
      if (parent.closest(".katex, button")) return NodeFilter.FILTER_REJECT;
      return NodeFilter.FILTER_ACCEPT;
    },
  });
  let current = walker.nextNode();
  while (current) {
    textNodes.push(current as Text);
    current = walker.nextNode();
  }

  let remaining = addedChars;
  for (let i = textNodes.length - 1; i >= 0 && remaining > 0; i -= 1) {
    const node = textNodes[i];
    const value = node.nodeValue ?? "";
    if (!value) continue;

    const take = Math.min(value.length, remaining);
    const keepLen = value.length - take;
    const prefix = value.slice(0, keepLen);
    const suffix = value.slice(keepLen);
    remaining -= take;

    const frag = document.createDocumentFragment();
    if (prefix) {
      frag.appendChild(document.createTextNode(prefix));
    }

    // Split larger bursts into micro-slices so text glides in like TUI's assistant fade.
    const sliceSize = suffix.length > 12 ? Math.ceil(suffix.length / 4) : suffix.length;
    const pieces: string[] = [];
    for (let pos = 0; pos < suffix.length; pos += sliceSize) {
      pieces.push(suffix.slice(pos, pos + sliceSize));
    }
    for (let p = 0; p < pieces.length; p += 1) {
      const span = document.createElement("span");
      span.className = "stream-token-fade";
      const delayMs = Math.min(110, p * 24);
      if (delayMs > 0) {
        span.style.animationDelay = `${delayMs}ms`;
      }
      span.textContent = pieces[p];
      frag.appendChild(span);
    }
    node.parentNode?.replaceChild(frag, node);
  }
}

function RenderedSegment(props: { block: string }) {
  let containerRef: HTMLDivElement | undefined;
  const html = createMemo(() => renderMarkdownBlock(props.block, t("messages.copy")));

  createEffect(() => {
    const rendered = html();
    const el = containerRef;
    if (!el) return;
    el.innerHTML = rendered;
    void enhanceMermaid(el);
  });

  return (
    <div
      ref={containerRef}
      class="markdown-body"
      onClick={handleCodeCopyClick}
    />
  );
}

function StreamingSegment(props: { block: string }) {
  let containerRef: HTMLDivElement | undefined;
  let prevLen = 0;

  const html = createMemo(() => renderMarkdownBlock(props.block, t("messages.copy")));

  createEffect(() => {
    const rendered = html();
    const el = containerRef;
    if (!el) return;
    el.innerHTML = rendered;
    const nextLen = el.textContent?.length ?? 0;
    const added = nextLen > prevLen ? Math.min(nextLen - prevLen, 96) : 0;
    prevLen = nextLen;
    if (added > 0) {
      applyTailFade(el, added);
    }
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

  const completedBlocks = createMemo(() => {
    const all = blocks();
    if (!props.streaming || all.length === 0) {
      return all;
    }
    return all.slice(0, -1);
  });

  const trailingBlock = createMemo(() => {
    if (!props.streaming) {
      return "";
    }
    const all = blocks();
    return all.length > 0 ? all[all.length - 1] : "";
  });

  return (
    <div class="space-y-2.5">
      <Show
        when={props.streaming}
        fallback={
          <For each={completedBlocks()}>{(block) => <RenderedSegment block={block} />}</For>
        }
      >
        <Index each={completedBlocks()}>
          {(block) => <RenderedSegment block={block()} />}
        </Index>
        <Show when={trailingBlock()}>
          {(block) => <StreamingSegment block={block()} />}
        </Show>
      </Show>
    </div>
  );
}
