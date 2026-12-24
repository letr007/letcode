import assert from "node:assert/strict";
import { test } from "node:test";
import {
  ComposerUndoHistory,
  MAX_COMPOSER_UNDO_ENTRIES,
  classifyInputUndoGroup,
  composerEditShortcut,
  deleteToEnd,
  deleteToStart,
  historyDraftSnapshot,
} from "../src/components/composerEdit.ts";

function keyEvent(overrides) {
  return {
    key: "",
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
    altKey: false,
    isComposing: false,
    ...overrides,
  };
}

test("maps TUI-aligned composer shortcuts and ignores Ctrl+W and IME composition", () => {
  assert.equal(composerEditShortcut(keyEvent({ key: "z", ctrlKey: true })), "undo");
  assert.equal(composerEditShortcut(keyEvent({ key: "Z", metaKey: true })), "undo");
  assert.equal(composerEditShortcut(keyEvent({ key: "y", ctrlKey: true })), "redo");
  assert.equal(
    composerEditShortcut(keyEvent({ key: "z", metaKey: true, shiftKey: true })),
    "redo",
  );
  assert.equal(
    composerEditShortcut(keyEvent({ key: "Z", ctrlKey: true, shiftKey: true })),
    "redo",
  );
  assert.equal(
    composerEditShortcut(keyEvent({ key: "u", ctrlKey: true })),
    "delete-to-start",
  );
  assert.equal(
    composerEditShortcut(keyEvent({ key: "k", ctrlKey: true })),
    "delete-to-end",
  );

  assert.equal(composerEditShortcut(keyEvent({ key: "w", ctrlKey: true })), null);
  assert.equal(composerEditShortcut(keyEvent({ key: "y", metaKey: true })), null);
  assert.equal(composerEditShortcut(keyEvent({ key: "u", metaKey: true })), null);
  assert.equal(composerEditShortcut(keyEvent({ key: "k", metaKey: true })), null);
  assert.equal(
    composerEditShortcut(keyEvent({ key: "z", ctrlKey: true, isComposing: true })),
    null,
  );
  assert.equal(
    composerEditShortcut(keyEvent({ key: "z", ctrlKey: true, altKey: true })),
    null,
  );
});

test("deleteToStart and deleteToEnd update text and cursor and skip no-ops", () => {
  assert.equal(deleteToStart("hello world", 0, 0), null);
  assert.deepEqual(deleteToStart("hello world", 6, 6), {
    text: "world",
    selectionStart: 0,
    selectionEnd: 0,
  });
  assert.deepEqual(deleteToStart("hello world", 2, 6), {
    text: "world",
    selectionStart: 0,
    selectionEnd: 0,
  });

  assert.equal(deleteToEnd("hello world", 11, 11), null);
  assert.deepEqual(deleteToEnd("hello world", 5, 5), {
    text: "hello",
    selectionStart: 5,
    selectionEnd: 5,
  });
  assert.deepEqual(deleteToEnd("hello world", 5, 8), {
    text: "hello",
    selectionStart: 5,
    selectionEnd: 5,
  });
});

test("undo history coalesces typing by word/whitespace, breaks on cursor jump, and restores shell mode", () => {
  const history = new ComposerUndoHistory();
  const snap = (text, cursor, shellMode = false) => ({
    text,
    selectionStart: cursor,
    selectionEnd: cursor,
    shellMode,
  });

  history.record(snap("", 0), classifyInputUndoGroup("insertText", "h", 0, 0), 1);
  history.record(snap("h", 1), classifyInputUndoGroup("insertText", "i", 1, 1), 2);
  history.record(snap("hi", 2), classifyInputUndoGroup("insertText", " ", 2, 2), 3);
  history.record(snap("hi ", 3), classifyInputUndoGroup("insertText", "a", 3, 3), 4);

  const afterFirstUndo = history.undo(snap("hi a", 4));
  assert.deepEqual(afterFirstUndo, snap("hi ", 3));
  const afterSecondUndo = history.undo(afterFirstUndo);
  assert.deepEqual(afterSecondUndo, snap("", 0));
  assert.equal(history.undo(afterSecondUndo), null);

  const afterRedo = history.redo(afterSecondUndo);
  assert.deepEqual(afterRedo, snap("hi ", 3));

  // New edit clears redo stack and cursor jump breaks coalescing.
  history.record(snap("hi ", 3), "insert-word", 4);
  assert.equal(history.redo(snap("hi x", 4)), null);
  history.record(snap("hi x", 1), "insert-word", 2);
  assert.deepEqual(history.undo(snap("h!i x", 2)), snap("hi x", 1));
  assert.deepEqual(history.undo(snap("hi x", 1)), snap("hi ", 3));

  // Shell mode transitions are restored by undo and redo.
  history.clear();
  history.record(snap("", 0, false), "discrete", 0);
  history.record(snap("", 0, true), "discrete", 2);
  const undoneShellEdit = history.undo(snap("ls", 2, true));
  assert.deepEqual(undoneShellEdit, snap("", 0, true));
  const undoneShellEnter = history.undo(undoneShellEdit);
  assert.deepEqual(undoneShellEnter, snap("", 0, false));
  assert.deepEqual(history.redo(undoneShellEnter), snap("", 0, true));
});

test("undo history enforces maximum entry capacity", () => {
  const history = new ComposerUndoHistory();
  for (let i = 0; i < MAX_COMPOSER_UNDO_ENTRIES + 5; i += 1) {
    history.record(
      { text: `s${i}`, selectionStart: 0, selectionEnd: 0, shellMode: false },
      "discrete",
      null,
    );
  }
  let count = 0;
  let current = { text: "final", selectionStart: 0, selectionEnd: 0, shellMode: false };
  while (true) {
    const prev = history.undo(current);
    if (!prev) break;
    current = prev;
    count += 1;
  }
  assert.equal(count, MAX_COMPOSER_UNDO_ENTRIES);
  assert.equal(current.text, "s5");
});

test("history selection replaces the draft as one undoable edit, including skills and attachments", () => {
  const history = new ComposerUndoHistory();
  const before = {
    text: "draft", selectionStart: 1, selectionEnd: 4, shellMode: true,
    resources: {
      attachments: [{ attachment_id: "old", previewUrl: "blob:old" }],
      skills: ["existing"],
    },
  };
  const selected = historyDraftSnapshot({
    entry_id: "entry-3", text: "recalled", selected_skills: ["inspect"],
    attachments: [{ attachment_id: "new", label: "spec.pdf" }],
  });
  history.record(before, "discrete", selected.selectionEnd);
  assert.equal(selected.shellMode, false);
  assert.deepEqual(selected.resources.historySkills, { entry_id: "entry-3", names: ["inspect"] });
  assert.equal(selected.selectionEnd, selected.text.length);
  assert.deepEqual(history.undo(selected), before);
  assert.equal(history.undo(before), null);
  assert.deepEqual(history.redo(before), selected);
  assert.deepEqual(history.undo(selected), before);

  const queued = historyDraftSnapshot({
    submission_id: "queued", text: "", selected_skills: ["review", "inspect"], attachment_count: 1,
    history_skills: { entry_id: "entry-7", names: ["inspect"] },
  });
  history.record(before, "discrete", queued.selectionEnd);
  assert.deepEqual(queued.resources.attachments, []);
  assert.deepEqual(queued.resources.historySkills, { entry_id: "entry-7", names: ["inspect"] });
  assert.deepEqual(history.undo(queued), before);
  assert.deepEqual(history.redo(before), queued);
});
