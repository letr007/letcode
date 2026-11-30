import { For, Index, Show, createMemo } from "solid-js";
import { t } from "../i18n";
import { renderMarkdownBlock, splitMarkdownBlocks } from "../markdown";

interface MarkdownBlockProps {
  content: string;
  streaming?: boolean;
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

function RenderedSegment(props: { block: string }) {
  const html = createMemo(() => renderMarkdownBlock(props.block, t("messages.copy")));
  return (
    <div
      class="markdown-body"
      onClick={handleCodeCopyClick}
      innerHTML={html()}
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
          {(block) => <RenderedSegment block={block()} />}
        </Show>
      </Show>
    </div>
  );
}
