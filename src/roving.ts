/** Standard WAI-ARIA roving-tabindex keyboard handler for radiogroups (Arrow/Home/End). */
export function rovingRadioKey(
  e: KeyboardEvent,
  index: number,
  total: number,
  onSelect: (next: number) => void,
  group: HTMLElement | undefined,
  selector = '[role="radio"], [role="menuitemradio"]',
) {
  if (total < 2 || e.metaKey || e.ctrlKey || e.altKey) return;
  let next: number | null = null;
  if (e.key === "ArrowRight" || e.key === "ArrowDown") next = (index + 1) % total;
  else if (e.key === "ArrowLeft" || e.key === "ArrowUp") next = (index - 1 + total) % total;
  else if (e.key === "Home") next = 0;
  else if (e.key === "End") next = total - 1;
  if (next === null) return;
  e.preventDefault();
  onSelect(next);
  const radios = group?.querySelectorAll<HTMLElement>(selector);
  radios?.[next]?.focus();
}
