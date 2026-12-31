# letcode TUI Help

## Quick start

- Press `Tab` to switch between contents and text. Press `←` to focus contents, or `→` / `Enter` to focus document text.
- Press `↑` / `↓` or `k` / `j` to select a chapter or scroll the text.
- Press `PgUp` / `PgDn` to page, or `Home` / `End` to reach the top or bottom.
- Press `Esc` or `q` to close help.

Wide terminals show both panes. Use `Tab` to switch panes in narrow terminals.

Start letcode from your project directory.

```sh
letcode
```

- Use `/model` to choose a configured model.
- Use `/permission` to check the permission mode.
- Type `/init` on its own to discuss project requirements and how the agent should work. Review the draft or diff and confirm whether to save `AGENTS.md` in the workspace root.
- Type a task and press `Enter`. Include the goal and relevant files.
- Type `/help` or `/?` to open this manual.

Type `/` for command completion.
Use `↑` / `↓` to choose an entry and `Tab` to insert it.
Add any arguments before submitting the completed command.

## Command reference

{{commands}}

## Keyboard shortcuts

**Main input**

These keys apply outside dialogs, questions, approval requests, and completion lists.

- `Enter` submits input. `Shift+Enter`, `Alt+Enter`, `Ctrl+Enter`, or `Ctrl+J` inserts a newline.
- `←` / `→` move the cursor. `Backspace` / `Delete` remove text.
- `Home` / `Ctrl+A` move to the start of the input.
- `End` / `Ctrl+E` move to the end of the input.
- `Ctrl+U` deletes to the start of the input. `Ctrl+K` deletes to the end. `Ctrl+W` deletes the previous word.
- `Ctrl+Z` undoes an input edit. `Ctrl+Y` redoes an input edit.
- `↑` / `↓` recall previous or next input.
- `PgUp` / `PgDn` scroll the conversation. `Ctrl+End` returns to the bottom.
- `Ctrl+V` / `Cmd+V`, `Alt+V` or `Shift+Insert` paste from the clipboard.
- `Ctrl+Backspace` removes the last queued message and preserves the input draft.
- `Ctrl+T` cycles the reasoning effort supported by the current model.
- `Esc` clears a text selection. Otherwise, press it twice to interrupt active work.
- `Ctrl+C` copies selected text. Without a selection, it uses the same interrupt
  confirmation during a running turn and quits when the main turn is idle.

Terminals must report the key combination for it to work.
In particular, some terminals cannot distinguish `Ctrl+Backspace` from `Backspace`, and Windows ConPTY collapses `Shift+Enter` into `Enter` (use `Ctrl+Enter`, `Alt+Enter`, or `Ctrl+J` instead).

**Ctrl+X shortcuts**

Press `Ctrl+X`, release it, then press the next key.
Normally, close dialogs and completion lists first. You can still open a side conversation and switch focus while a question or approval is pending.

- `b` toggles the session panel. When it covers the side conversation, press `Ctrl+X b` again to restore the conversation and focus.
- `w` opens or closes a side conversation. Use `Ctrl+X` then `←` / `→` to focus either conversation or click its pane.
- `m`, `p`, `r`, `t` open model, permission, reasoning effort, and thinking-display options.
- `a`, `c`, `i`, `s` open expert models, context details, MCP tools, and skills.
- `h` or `?` opens help.
  In a child view with empty input, `h` browses the previous child; use `?` to open help.
- From the main view, `↓` opens the first child. `←` / `→` browse children.
- `↑` returns to the parent view.

**Dialogs and child views**

- In selection dialogs, press `↑` / `↓` to choose an item, `Enter` to confirm, and `Esc` to close.
- In searchable dialogs, type to filter the list and press `Backspace` to edit the filter.
  In non-searchable selection dialogs, press `k` / `j` to move between items.
- In the session picker, press `←` / `→` to switch between this workspace and all workspaces.
- In the configuration editor, press `Enter` or `→` to edit a field or enter a table.
  Press `←` or `Esc` to collapse an expanded list, or `Esc` to leave a table.
  Editable arrays support `a` to append and `d` or `Delete` to remove items.
  Outside a field editor, press `Ctrl+S` to save the draft. Closing with unsaved changes offers save, discard, or continue editing.
- In a child view with empty input, press `↑` to return to the parent.
  Press `←` / `→` or `h` / `l` to browse children; press `j` / `k` to scroll the conversation.
- From the main input or a child view, press `Alt+←` / `Alt+→` to browse children,
  and `Alt+↑` to return to the parent.
- In questions, press `Tab` to switch tabs and `↑` / `↓` to select an answer.
  Press `Enter` to select or edit an answer, then submit from the confirmation tab.

## Sessions and context

**Side conversations**

Use `/btw question` or `/side question` even while the main task runs. The side conversation takes a snapshot of the main context, model and reasoning effort when opened. Ask follow-ups there. Messages stay separate; copy what you need manually. Both panes share the working directory. The side agent is instructed to explore by default and edit only on explicit request, under the usual approvals.

Panes sit side by side by default. Set `skin = "stacked"` in the theme file to stack them vertically. Use `Ctrl+X` then `↑` or `↓` to focus the upper or lower pane. Drag the divider to resize. When space is limited, only the focused pane is visible. Type `/` in the side pane to see available commands. Side conversations and subagent views are mutually exclusive.

Click `×` in the side pane’s title bar to close the conversation. Click again to confirm if work is running or a draft is unsent. In the side pane, `Esc` dismisses selections or dialogs first, interrupts a running turn, or closes an idle conversation. Closing discards the conversation. Reopening takes a new snapshot.

Conversation events are recorded in session logs.
`/resume` opens a picker; `/resume <session_id>` restores a session by ID or prefix.
The picker initially lists sessions from the current workspace.
Restoring a conversation does not restart unfinished tools or background processes.

`/new` starts a separate conversation.
Finish or interrupt current work before creating, restoring or navigating a session.
Use `/exit` or `/quit` to leave the TUI when no work is running.

Messages submitted during a running turn are queued and marked `QUEUED`.
`global.submit_while_running = "insert"` (default) sends the next message at the next tool batch boundary or turn end, while `"queue"` waits for the whole turn to finish.
`Ctrl+Backspace` removes the newest message that has not yet been dispatched.
It leaves the current execution and input draft unchanged.
Removed messages remain in input history and can be recalled with `↑`.

- `/context` opens details about the current context.
- `/compact` invokes the internal `historian` to summarize history and reduce active context.
- `/tree` opens conversation history for navigation.
- `/undo` moves to the previous completed turn. `/redo` moves forward again.

History navigation changes the conversation context and preserves recorded history.
It does not undo edits to your project files.
Compaction summarizes history; session logs retain the original records.

## Experts and child sessions

The main agent delegates tasks with the `agent__*` tools.
Specify the task, expected result and target paths to the main agent.
`fixer` and `general` require non-empty `owned_paths` to acquire write locks.

`/agents` configures expert model choices; it does not start a task.
`reviewer` handles permission review and `historian` handles context summaries.

`/child` toggles between parent and child views.
`/child first`, `/child next` and `/child prev` select a child to read.
`/child list` opens the member list, including all depths in swarm mode.
`/child <session_id>` opens a specific member.
Viewing a child session does not take over execution or change the active parent session.
Continuing an ended child session requires explicit takeover; in swarm mode, members can also be resumed by sending messages with `agent__send`.

Tasks can be listed, inspected, waited for or cancelled with
`agent__jobs`, `agent__status`, `agent__wait` and `agent__cancel`; swarm mode also provides `agent__send` to message same-tree sessions.
Other letcode main sessions running on this machine are listed with `peer__discover` and messaged with `peer__send`; a reply arrives as a separate message.
Read-only tasks can run concurrently. Overlapping read/write scopes conflict;
conflicting tasks are rejected rather than queued. In expert mode, children cannot delegate again; swarm mode allows members to continue delegating.

## Permissions and settings

Use `/permission` or `/perm` to inspect the mode.
Use a mode argument to change it, for example `/permission default`.

- `safe` requests approval for ordinary tool calls.
- `default` allows classified read and preview calls and asks about writes,
  commands and unknown calls. Web fetches and access outside the workspace also need approval.
- `auto` uses the same classification and sends approval requests to `reviewer`.
  `reviewer` can request justification, ask for user approval, or deny a call.
- `yolo` skips mode-based approval prompts. Tool scopes and child path limits still apply.

Tool classification is not a guarantee that a shell command has no side effects.

In an approval request, `←` / `→` choose an option and `Enter` confirms it.
`y` / `o` allow once; `n` / `d` deny. `a` grants session approval when offered.
`↑` / `↓` or `k` / `j` scroll the conversation while approval is pending.
Session approval covers the displayed resource or call scope, not every future operation.
Changing the mode clears those grants. A new session does not inherit them.

- `/model` chooses a configured model. `/reasoning` chooses a supported effort.
- `/display` changes thinking and tool display together.
- `/panel`, `/scrollbar` and `/theme` adjust the interface.
- `/redact` toggles redaction for newly written content. Each session applies the change in queue order.
- `/language en` and `/language zh-CN` change the interface language.
- `/mcp` browses MCP services and tools. `/skill` browses local skills.
- `/config` opens the configuration editor. Field edits remain a draft until saved.
- `/status` opens usage statistics. Press `←` / `→` to switch between all workspaces and this workspace.

Model, permission and reasoning changes made during a turn take effect after it ends.
`Ctrl+S` in the configuration editor saves only configuration.

## Run shell commands directly

Type `!` in an empty input box to enter shell mode, for example `!git status`.
Press `Enter` to run the command and return to normal input.
Press `Esc` to leave shell mode, or `Backspace` when the command is empty.

Commands can run alongside a model turn.
Press `Ctrl+X`, then `k`, to cancel the most recently started command that is still running.

Each command starts in the current workspace and uses a separate shell.
Changes made with `cd` or to environment variables apply within that command.
Results are saved to the session and included in the context of later model requests.
