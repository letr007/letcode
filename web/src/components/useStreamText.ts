import { type Accessor, createMemo } from "solid-js";
import { streamRevision, streamTextView } from "./streamText";

export function useStreamText(
  key: Accessor<string | null | undefined>,
  full: Accessor<string>,
): { text: Accessor<string>; pending: Accessor<boolean> } {
  const view = createMemo(() => {
    const text = full();
    const streamKey = key();
    if (!streamKey) {
      return { text, pending: false };
    }
    streamRevision();
    return streamTextView(streamKey, text);
  });

  return {
    text: () => view().text,
    pending: () => view().pending,
  };
}
