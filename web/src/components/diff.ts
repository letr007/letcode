export interface DiffRow {
  kind: "add" | "del" | "hunk" | "meta" | "context";
  text: string;
  oldLine: number | null;
  newLine: number | null;
}

export interface DiffFile {
  path: string;
  rows: DiffRow[];
  added: number;
  removed: number;
  digits: number;
}

function fileLabel(before: string, after: string) {
  const oldPath = before.split("\t")[0].replace(/^a\//, "");
  const newPath = after.split("\t")[0].replace(/^b\//, "");
  if (newPath === "/dev/null") return oldPath;
  if (oldPath === "/dev/null" || oldPath === newPath) return newPath;
  return `${oldPath} → ${newPath}`;
}

export function parseDiff(text: string): DiffFile[] {
  const files: DiffFile[] = [];
  const lines = text.split(/\r?\n/);
  if (lines.at(-1) === "") lines.pop();
  let file: DiffFile = { path: "", rows: [], added: 0, removed: 0, digits: 0 };
  let oldLine = 0;
  let newLine = 0;
  let oldLeft = 0;
  let newLeft = 0;
  let gitHeader = false;
  let fragment = false;

  function start(path: string) {
    if (file.path || file.rows.length) files.push(file);
    file = { path, rows: [], added: 0, removed: 0, digits: 0 };
    oldLine = newLine = oldLeft = newLeft = 0;
    fragment = false;
  }

  function push(kind: DiffRow["kind"], value: string) {
    const before = kind === "del" || kind === "context";
    const after = kind === "add" || kind === "context";
    const old = before && oldLeft > 0 ? oldLine++ : null;
    const next = after && newLeft > 0 ? newLine++ : null;
    if (old !== null) oldLeft--;
    if (next !== null) newLeft--;
    if (old !== null || next !== null) {
      file.digits = Math.max(file.digits, String(Math.max(old ?? 0, next ?? 0)).length);
    }
    if (kind === "add") file.added++;
    if (kind === "del") file.removed++;
    file.rows.push({ kind, text: value, oldLine: old, newLine: next });
  }

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.startsWith("diff --git ")) {
      const paths = line.match(/^diff --git (a\/.+) (b\/.+)$/);
      start(paths ? fileLabel(paths[1], paths[2]) : line.slice(11));
      gitHeader = true;
    } else if (
      !oldLeft && !newLeft && line.startsWith("--- ") && lines[i + 1]?.startsWith("+++ ") &&
      (!fragment || lines[i + 2] === "@@")
    ) {
      const path = fileLabel(line.slice(4), lines[++i].slice(4));
      if (gitHeader) file.path = path;
      else if (file.path !== path || !path) start(path);
      gitHeader = false;
    } else if (line.startsWith("@@")) {
      gitHeader = false;
      const write = line.match(/^@@ (?:write|append) (.+) \(\d+\) @@$/);
      if (write) {
        start(write[1]);
        fragment = true;
        continue;
      }
      const hunk = line.match(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/);
      fragment = line === "@@";
      oldLine = Number(hunk?.[1] ?? 0);
      newLine = Number(hunk?.[3] ?? 0);
      oldLeft = hunk ? Number(hunk[2] ?? 1) : 0;
      newLeft = hunk ? Number(hunk[4] ?? 1) : 0;
      if (line !== "@@" || file.rows.length) push("hunk", line);
    } else if (line.startsWith("+")) {
      push("add", line.slice(1));
    } else if (line.startsWith("-")) {
      push("del", line.slice(1));
    } else if (line.startsWith(" ")) {
      push("context", line.slice(1));
    } else if (!(gitHeader && line.startsWith("index "))) {
      push("meta", line);
    }
  }
  if (file.path || file.rows.length) files.push(file);
  return files;
}

export function diffStats(text: string) {
  const files = parseDiff(text);
  return {
    added: files.reduce((n, file) => n + file.added, 0),
    removed: files.reduce((n, file) => n + file.removed, 0),
    lines: files.reduce((n, file) => n + file.rows.length, 0),
  };
}
