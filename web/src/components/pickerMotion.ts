export function pickerDuration(open: boolean, keyboard: boolean, touch: boolean) {
  if (keyboard) return open ? 160 : 110;
  if (touch) return open ? 280 : 190;
  return open ? 230 : 150;
}

export function setPickerMotion(panel: HTMLElement, trigger: HTMLElement, duration: number, open: boolean) {
  const from = trigger.getBoundingClientRect();
  const to = panel.getBoundingClientRect();
  if (!from.width || !from.height || !to.width || !to.height) return false;

  const radius = parseFloat(getComputedStyle(trigger).borderTopLeftRadius);
  panel.style.setProperty("--picker-time", `${duration}ms`);
  panel.style.setProperty(
    "--picker-from",
    `translate(${from.left - to.left}px, ${from.top - to.top}px) scale(${from.width / to.width}, ${from.height / to.height})`,
  );
  panel.style.setProperty("--picker-radius", `${radius * to.width / from.width}px / ${radius * to.height / from.height}px`);

  if (open) {
    const list = panel.querySelector<HTMLElement>("[data-picker-list]");
    const bounds = list?.getBoundingClientRect();
    const rows: HTMLElement[] = [];
    for (const row of panel.querySelectorAll<HTMLElement>("[data-picker-row]")) {
      if (bounds && list?.contains(row)) {
        const rect = row.getBoundingClientRect();
        if (rect.bottom <= bounds.top || rect.top >= bounds.bottom) continue;
      }
      rows.push(row);
    }
    if (to.top < from.top) rows.reverse();
    rows.forEach((row, index) => {
      row.style.setProperty("--picker-stagger", `${Math.min(index, 5) * 8}ms`);
    });
  }
  return true;
}
