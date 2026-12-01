const ART_LEFT = [
  "▄          ▄  ",
  "█    █▀▀█ ▀█▀▀",
  "█    █▀▀▀  █  ",
  "▀▀▀▀ ▀▀▀▀  ▀▀▀",
];

const ART_RIGHT = [
  "             ▄     ",
  "█▀▀▀ █▀▀█ █▀▀█ █▀▀█",
  "█    █  █ █  █ █▀▀▀",
  "▀▀▀▀ ▀▀▀▀ ▀▀▀▀ ▀▀▀▀",
];

function buildMergedPath(rows: readonly string[], xOffset: number): string {
  const height = rows.length * 2;
  const width = rows[0].length;
  const grid: boolean[][] = Array.from({ length: height }, () =>
    Array<boolean>(width).fill(false),
  );

  for (let r = 0; r < rows.length; r += 1) {
    const line = rows[r];
    for (let c = 0; c < line.length; c += 1) {
      const ch = line[c];
      if (ch === "█") {
        grid[r * 2][c] = true;
        grid[r * 2 + 1][c] = true;
      } else if (ch === "▀") {
        grid[r * 2][c] = true;
      } else if (ch === "▄") {
        grid[r * 2 + 1][c] = true;
      }
    }
  }

  // Merge adjacent filled pixels into maximal rectangles so no internal seams exist.
  const visited: boolean[][] = Array.from({ length: height }, () =>
    Array<boolean>(width).fill(false),
  );
  const commands: string[] = [];

  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      if (!grid[y][x] || visited[y][x]) continue;

      let w = 1;
      while (x + w < width && grid[y][x + w] && !visited[y][x + w]) {
        w += 1;
      }

      let h = 1;
      outer: while (y + h < height) {
        for (let dx = 0; dx < w; dx += 1) {
          if (!grid[y + h][x + dx] || visited[y + h][x + dx]) {
            break outer;
          }
        }
        h += 1;
      }

      for (let dy = 0; dy < h; dy += 1) {
        for (let dx = 0; dx < w; dx += 1) {
          visited[y + dy][x + dx] = true;
        }
      }

      commands.push(`M${x + xOffset} ${y}h${w}v${h}h-${w}Z`);
    }
  }

  return commands.join("");
}

const LEFT_PATH = buildMergedPath(ART_LEFT, 0);
const RIGHT_PATH = buildMergedPath(ART_RIGHT, ART_LEFT[0].length + 1);

export function LetcodeLogo(props: { class?: string }) {
  return (
    <svg
      viewBox="0 1 34 6"
      role="img"
      aria-label="letcode"
      shape-rendering="crispEdges"
      class={props.class ?? "h-12 w-auto select-none sm:h-16"}
    >
      <path d={LEFT_PATH} fill="var(--text-muted)" />
      <path d={RIGHT_PATH} fill="var(--text-primary)" />
    </svg>
  );
}
