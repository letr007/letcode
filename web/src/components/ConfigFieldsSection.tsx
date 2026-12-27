import { For, Show, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import * as api from "../api";
import { t, type I18nKey } from "../i18n";
import { showNotice } from "../store";
import type { ConfigEntryUpdate, ConfigSnapshotResponse } from "../types";
import { formatConfigError } from "./configError";
import { SegmentedControl } from "./SelectMenu";

export interface ConfigField {
  path: string[];
  kind: "integer" | "float" | "bool";
  label: I18nKey;
  hint?: I18nKey;
  min?: number;
  max?: number;
  advanced?: boolean;
  alias?: string[];
}

interface Props {
  title: I18nKey;
  description?: I18nKey;
  fields: ConfigField[];
  config: ConfigSnapshotResponse;
  onUpdated: (next: ConfigSnapshotResponse) => void;
  onDirtyChange?: (dirty: boolean) => void;
}

const keyOf = (path: string[]) => path.join(".");

export function ConfigFieldsSection(props: Props) {
  const [drafts, setDrafts] = createSignal<Record<string, string>>({});
  const [showAdvanced, setShowAdvanced] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);

  const entry = (path: string[]) =>
    props.config.entries.find((item) => keyOf(item.path) === keyOf(path));

  function stored(field: ConfigField): { value: string; fallback: string } {
    const own = entry(field.path);
    const alias = field.alias ? entry(field.alias) : undefined;
    if (own && !own.is_default) return { value: own.display, fallback: "" };
    if (alias && !alias.is_default) return { value: alias.display, fallback: own?.display ?? "" };
    if (field.kind === "bool") return { value: own?.display ?? "", fallback: "" };
    return { value: "", fallback: own?.display ?? "" };
  }

  let prevStored: Record<string, string> | null = null;

  createEffect(
    on(
      () => props.config,
      () => {
        const nextStored = Object.fromEntries(
          props.fields.map((field) => [keyOf(field.path), stored(field).value]),
        );
        setDrafts((current) => {
          const next: Record<string, string> = {};
          for (const field of props.fields) {
            const k = keyOf(field.path);
            const cur = current[k];
            const wasDirty =
              prevStored !== null &&
              cur !== undefined &&
              cur.trim() !== (prevStored[k] ?? "");
            next[k] = wasDirty ? cur : nextStored[k];
          }
          return next;
        });
        prevStored = nextStored;
        setError(null);
      },
    ),
  );

  const draft = (field: ConfigField) => drafts()[keyOf(field.path)] ?? "";
  const setDraft = (field: ConfigField, value: string) =>
    setDrafts((current) => ({ ...current, [keyOf(field.path)]: value }));
  const dirty = (field: ConfigField) => draft(field).trim() !== stored(field).value;

  function invalid(field: ConfigField): boolean {
    const text = draft(field).trim();
    if (!text || field.kind === "bool") return false;
    if (field.kind === "integer" && !/^\d+$/.test(text)) return true;
    const value = Number(text);
    if (!Number.isFinite(value)) return true;
    if (field.min !== undefined && value < field.min) return true;
    if (field.max !== undefined && value > field.max) return true;
    return false;
  }

  const changed = createMemo(() => props.fields.filter(dirty));
  const hasInvalid = createMemo(() => props.fields.some(invalid));

  createEffect(() => {
    props.onDirtyChange?.(changed().length > 0);
  });
  onCleanup(() => props.onDirtyChange?.(false));

  async function save() {
    if (saving() || changed().length === 0 || hasInvalid()) return;
    const updates: ConfigEntryUpdate[] = [];
    for (const field of changed()) {
      const value = draft(field).trim();
      updates.push(
        value
          ? { path: field.path, kind: field.kind, value }
          : { path: field.path, kind: field.kind, delete: true },
      );
      const alias = field.alias ? entry(field.alias) : undefined;
      if (field.alias && alias && !alias.is_default) {
        updates.push({ path: field.alias, kind: field.kind, delete: true });
      }
    }
    setSaving(true);
    setError(null);
    try {
      const next = await api.updateConfig({ revision: props.config.revision, set_entries: updates });
      props.onUpdated(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(formatConfigError(err));
    } finally {
      setSaving(false);
    }
  }

  function renderField(field: ConfigField) {
    const id = `config-field-${keyOf(field.path).replace(/[^a-zA-Z0-9]+/g, "-")}`;
    return (
      <div class="min-w-0">
        <label for={id} class="mb-1 block text-[11px] text-[var(--text-muted)]">
          {t(field.label)}
        </label>
        <Show
          when={field.kind !== "bool"}
          fallback={
            <SegmentedControl
              id={id}
              value={draft(field) === "false" ? "false" : "true"}
              options={[
                { value: "true", label: t("settings.providers.capabilityOn") },
                { value: "false", label: t("settings.providers.capabilityOff") },
              ]}
              disabled={saving()}
              ariaLabel={t(field.label)}
              onChange={(value) => setDraft(field, value)}
            />
          }
        >
          <input
            id={id}
            type="text"
            inputmode={field.kind === "integer" ? "numeric" : "decimal"}
            value={draft(field)}
            disabled={saving()}
            placeholder={stored(field).fallback || t("settings.config.unset")}
            aria-invalid={invalid(field)}
            onInput={(e) => setDraft(field, e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void save();
              }
            }}
            class={`w-full rounded-lg border bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none disabled:opacity-60 ${
              invalid(field)
                ? "border-[var(--danger-border)]"
                : "border-[var(--border-subtle)] focus:border-[var(--text-muted)]"
            }`}
          />
        </Show>
        <Show when={field.hint}>
          {(hint) => (
            <p class="mt-1 text-[10.5px] leading-snug text-[var(--text-muted)]">{t(hint())}</p>
          )}
        </Show>
      </div>
    );
  }

  const basic = () => props.fields.filter((field) => !field.advanced);
  const advanced = () => props.fields.filter((field) => field.advanced);

  return (
    <section class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-xs">
      <div class="border-b border-[var(--border-subtle)] px-4 py-2 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
        {t(props.title)}
      </div>
      <div class="space-y-3 p-4">
        <Show when={props.description}>
          {(description) => (
            <p class="text-[11px] leading-snug text-[var(--text-muted)]">{t(description())}</p>
          )}
        </Show>
        <div class="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <For each={basic()}>{renderField}</For>
        </div>
        <Show when={advanced().length > 0}>
          <button
            type="button"
            aria-expanded={showAdvanced()}
            onClick={() => setShowAdvanced((open) => !open)}
            class="press-scale inline-flex items-center gap-1 text-[11px] font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
          >
            <svg
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              stroke-width="1.6"
              class={`h-3 w-3 transition-transform ${showAdvanced() ? "rotate-90" : ""}`}
            >
              <path stroke-linecap="round" stroke-linejoin="round" d="m6 4 4 4-4 4" />
            </svg>
            {t("settings.config.more")}
          </button>
          <Show when={showAdvanced()}>
            <div class="anim-inline-in grid grid-cols-1 gap-3 sm:grid-cols-2">
              <For each={advanced()}>{renderField}</For>
            </div>
          </Show>
        </Show>
        <Show when={error()}>
          {(message) => (
            <div
              role="alert"
              class="anim-inline-in break-words rounded-md border border-[var(--danger-border)] bg-[var(--danger-soft)] px-2.5 py-1.5 text-[11px] text-[var(--danger)]"
            >
              {message()}
            </div>
          )}
        </Show>
        <div class="flex items-center justify-between gap-2">
          <span class="text-[10.5px] text-[var(--text-muted)]">
            <Show
              when={hasInvalid()}
              fallback={props.fields.some((field) => field.kind !== "bool") ? t("settings.config.emptyMeansDefault") : ""}
            >
              <span class="text-[var(--danger)]">{t("settings.config.invalid")}</span>
            </Show>
          </span>
          <button
            type="button"
            disabled={saving() || changed().length === 0 || hasInvalid()}
            onClick={() => void save()}
            class="press-scale inline-flex shrink-0 items-center gap-1.5 rounded-md bg-[var(--btn-primary-bg)] px-3 py-1 text-[11.5px] font-medium text-[var(--btn-primary-fg)] hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-30"
          >
            <Show when={saving()}>
              <span class="h-3 w-3 animate-spin rounded-full border-[1.5px] border-current border-t-transparent" />
            </Show>
            <span>{t("settings.providers.save")}</span>
          </button>
        </div>
      </div>
    </section>
  );
}
