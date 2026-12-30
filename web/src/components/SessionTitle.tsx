import { Show } from "solid-js";
import { useTitleRewrite } from "./useTitleRewrite";

interface SessionTitleProps {
  sessionId: string | null | undefined;
  title: string | null | undefined;
  placeholder?: string;
  class?: string;
  ref?: (element: HTMLSpanElement) => void;
}

export function SessionTitle(props: SessionTitleProps) {
  const rewrite = useTitleRewrite(() => props.sessionId, () => props.title);
  const label = () => props.title || props.placeholder || "";

  return (
    <span
      ref={props.ref}
      class={`inline-flex min-w-0 max-w-full align-bottom ${props.class ?? ""}`}
      title={label()}
      data-session-title={label()}
    >
      <span class="sr-only">{label()}</span>
      <span class="min-w-0 truncate" aria-hidden="true">
        {rewrite.active() ? rewrite.text() : label()}
      </span>
      <Show when={rewrite.active()}>
        <span class="session-title-caret shrink-0" aria-hidden="true">_</span>
      </Show>
    </span>
  );
}
