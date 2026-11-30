import { For, Index, Show, createMemo } from "solid-js";
import { renderMarkdownBlock, splitMarkdownBlocks } from "../markdown";

interface MarkdownBlockProps {
  content: string;
  streaming?: boolean;
}

function RenderedSegment(props: { block: string }) {
  const html = createMemo(() => renderMarkdownBlock(props.block));
  return <div class="markdown-body" innerHTML={html()} />;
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
    <div class="space-y-2">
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
