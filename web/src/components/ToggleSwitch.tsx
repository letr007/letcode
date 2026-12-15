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
      class={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors duration-[180ms] ease-[cubic-bezier(.32,.72,0,1)] disabled:cursor-not-allowed disabled:opacity-45 ${
        props.checked
          ? "border-[var(--accent)] bg-[var(--accent)]"
          : "border-[var(--border-strong)] bg-[var(--bg-input)]"
      }`}
    >
      <span
        class={`inline-block h-3.5 w-3.5 rounded-full shadow-sm transition-transform duration-[180ms] ease-[cubic-bezier(.32,.72,0,1)] ${
          props.checked
            ? "translate-x-[17px] bg-[var(--accent-ink)]"
            : "translate-x-[2px] bg-[var(--text-muted)]"
        }`}
      />
    </button>
  );
}
