export function ToggleSwitch(props: {
  checked: boolean;
  disabled?: boolean;
  onChange: () => void;
  ariaLabel: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={props.checked}
      aria-label={props.ariaLabel}
      disabled={props.disabled}
      onClick={() => props.onChange()}
      class="inline-flex size-[var(--control-height)] shrink-0 items-center justify-center rounded-lg disabled:cursor-not-allowed disabled:opacity-50 enabled:hover:aria-checked:[&>span]:bg-[var(--accent-hover)] enabled:hover:aria-[checked=false]:[&>span]:border-[var(--text-muted)]"
    >
      <span
        class={`inline-flex h-5 w-9 items-center rounded-full border transition-colors duration-[180ms] ease-[cubic-bezier(.32,.72,0,1)] motion-reduce:transition-none ${
          props.checked
            ? "border-[var(--accent)] bg-[var(--accent)]"
            : "border-[var(--border-strong)] bg-[var(--bg-input)]"
        }`}
      >
        <span
          class={`size-3.5 rounded-full transition-transform duration-[180ms] ease-[cubic-bezier(.32,.72,0,1)] motion-reduce:transition-none ${
            props.checked
              ? "translate-x-[18px] bg-[var(--accent-ink)]"
              : "translate-x-[2px] bg-[var(--text-muted)]"
          }`}
        />
      </span>
    </button>
  );
}
