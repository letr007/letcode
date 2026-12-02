import { createEffect, createSignal, on, onCleanup } from "solid-js";

export const LIST_EXIT_MS = 150;

export function useLeavingList<T>(
  items: () => readonly T[],
  key: (item: T) => string,
) {
  const [leaving, setLeaving] = createSignal<{ id: string; item: T }[]>([]);
  const timers = new Map<string, number>();

  createEffect(
    on(
      items,
      (next, prev) => {
        if (!prev) return;
        const nextIds = new Set(next.map(key));
        const removed = prev.filter((item) => !nextIds.has(key(item)));
        for (const id of nextIds) {
          window.clearTimeout(timers.get(id));
          timers.delete(id);
        }
        if (!removed.length && !leaving().some(entry => nextIds.has(entry.id))) return;
        setLeaving((current) => [
          ...current.filter((entry) => !nextIds.has(entry.id)),
          ...removed.map((item) => ({ id: key(item), item })),
        ]);
        for (const item of removed) {
          const id = key(item);
          window.clearTimeout(timers.get(id));
          timers.set(
            id,
            window.setTimeout(() => {
              setLeaving((current) => current.filter((entry) => entry.id !== id));
              timers.delete(id);
            }, LIST_EXIT_MS),
          );
        }
      },
      { defer: false },
    ),
  );

  onCleanup(() => {
    for (const timer of timers.values()) window.clearTimeout(timer);
    timers.clear();
  });

  const rendered = () => {
    const active = items();
    const activeIds = new Set(active.map(key));
    return [
      ...active,
      ...leaving()
        .filter((entry) => !activeIds.has(entry.id))
        .map((entry) => entry.item),
    ];
  };

  const isLeaving = (item: T) => {
    const id = key(item);
    return !items().some((active) => key(active) === id);
  };

  return Object.assign(rendered, { isLeaving });
}
