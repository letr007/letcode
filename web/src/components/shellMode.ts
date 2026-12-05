export function applyComposerInput(
  shellMode: boolean,
  value: string,
): { shellMode: boolean; text: string } {
  if (!shellMode && value.startsWith("!")) {
    return { shellMode: true, text: value.slice(1) };
  }
  return { shellMode, text: value };
}

export function composerShellKeyAction(
  shellMode: boolean,
  key: string,
  text: string,
): "exit" | null {
  if (!shellMode) return null;
  if (key === "Escape") return "exit";
  if (key === "Backspace" && text.length === 0) return "exit";
  return null;
}
