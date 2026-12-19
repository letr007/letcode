import type { QuestionSpec } from "../types";

export interface QuestionDraft {
  selected: string[][];
  customText: string[];
}

export function createQuestionDraft(count: number): QuestionDraft {
  return {
    selected: Array.from({ length: count }, () => []),
    customText: Array.from({ length: count }, () => ""),
  };
}

export function selectQuestionOption(
  draft: QuestionDraft,
  qIndex: number,
  label: string,
  multiple: boolean,
): QuestionDraft {
  const selected = draft.selected.map((arr) => [...arr]);
  const customText = [...draft.customText];
  const current = selected[qIndex] ?? [];
  if (multiple) {
    selected[qIndex] = current.includes(label)
      ? current.filter((item) => item !== label)
      : [...current, label];
  } else {
    selected[qIndex] = current.includes(label) ? [] : [label];
    customText[qIndex] = "";
  }
  return { selected, customText };
}

export function updateQuestionCustomText(
  draft: QuestionDraft,
  qIndex: number,
  value: string,
  multiple: boolean,
): QuestionDraft {
  const selected = draft.selected.map((arr) => [...arr]);
  const customText = [...draft.customText];
  customText[qIndex] = value;
  if (!multiple && value.trim().length > 0) {
    selected[qIndex] = [];
  }
  return { selected, customText };
}

export function buildQuestionAnswers(
  specs: readonly Pick<QuestionSpec, "multiple">[],
  draft: QuestionDraft,
): string[][] {
  return specs.map((spec, index) => {
    const extra = (draft.customText[index] ?? "").trim();
    if (spec.multiple) {
      const picks = [...(draft.selected[index] ?? [])];
      if (extra) {
        picks.push(extra);
      }
      return picks;
    }
    if (extra) {
      return [extra];
    }
    return (draft.selected[index] ?? []).slice(0, 1);
  });
}
