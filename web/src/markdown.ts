import DOMPurify from "dompurify";
import hljs from "highlight.js/lib/core";
import bash from "highlight.js/lib/languages/bash";
import css from "highlight.js/lib/languages/css";
import diff from "highlight.js/lib/languages/diff";
import go from "highlight.js/lib/languages/go";
import ini from "highlight.js/lib/languages/ini";
import java from "highlight.js/lib/languages/java";
import javascript from "highlight.js/lib/languages/javascript";
import json from "highlight.js/lib/languages/json";
import kotlin from "highlight.js/lib/languages/kotlin";
import python from "highlight.js/lib/languages/python";
import rust from "highlight.js/lib/languages/rust";
import sql from "highlight.js/lib/languages/sql";
import typescript from "highlight.js/lib/languages/typescript";
import xml from "highlight.js/lib/languages/xml";
import yaml from "highlight.js/lib/languages/yaml";
import katex from "katex";
import { Marked, Renderer, type Tokens } from "marked";

hljs.registerLanguage("rust", rust);
hljs.registerLanguage("rs", rust);
hljs.registerLanguage("typescript", typescript);
hljs.registerLanguage("ts", typescript);
hljs.registerLanguage("tsx", typescript);
hljs.registerLanguage("javascript", javascript);
hljs.registerLanguage("js", javascript);
hljs.registerLanguage("jsx", javascript);
hljs.registerLanguage("json", json);
hljs.registerLanguage("bash", bash);
hljs.registerLanguage("sh", bash);
hljs.registerLanguage("shell", bash);
hljs.registerLanguage("zsh", bash);
hljs.registerLanguage("python", python);
hljs.registerLanguage("py", python);
hljs.registerLanguage("go", go);
hljs.registerLanguage("java", java);
hljs.registerLanguage("kotlin", kotlin);
hljs.registerLanguage("css", css);
hljs.registerLanguage("xml", xml);
hljs.registerLanguage("html", xml);
hljs.registerLanguage("yaml", yaml);
hljs.registerLanguage("yml", yaml);
hljs.registerLanguage("ini", ini);
hljs.registerLanguage("toml", ini);
hljs.registerLanguage("sql", sql);
hljs.registerLanguage("diff", diff);

function escapeHtml(raw: string): string {
  return raw
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function renderLatex(expr: string, displayMode: boolean): string {
  try {
    const html = katex.renderToString(expr.trim(), {
      displayMode,
      throwOnError: false,
      strict: false,
      output: "htmlAndMathml",
    });
    return displayMode ? `<div class="katex-block">${html}</div>` : html;
  } catch {
    return escapeHtml(expr);
  }
}

interface ExtractedMath {
  source: string;
  placeholders: string[];
}

function extractMathOutsideCode(block: string): ExtractedMath {
  const placeholders: string[] = [];
  const stash = (expr: string, displayMode: boolean) => {
    const idx = placeholders.length;
    placeholders.push(renderLatex(expr, displayMode));
    return `@@LETCODE_MATH_${idx}@@`;
  };

  const codeTokens: string[] = [];
  const withHiddenCode = block
    .replace(/(^|\n)(`{3,}|~{3,})[^\n]*\n[\s\S]*?(?:\n\2[ \t]*(?=\n|$)|$)/g, (m) => {
      const idx = codeTokens.length;
      codeTokens.push(m);
      return `@@LETCODE_CODE_${idx}@@`;
    })
    .replace(/(`+)([^`\n]|[^`][\s\S]*?[^`])\1/g, (m) => {
      const idx = codeTokens.length;
      codeTokens.push(m);
      return `@@LETCODE_CODE_${idx}@@`;
    });

  let processed = withHiddenCode;

  processed = processed.replace(/\$\$([\s\S]+?)\$\$/g, (_, expr: string) =>
    stash(expr, true),
  );
  processed = processed.replace(/\\\[([\s\S]+?)\\\]/g, (_, expr: string) =>
    stash(expr, true),
  );

  processed = processed.replace(/\\\((.+?)\\\)/g, (_, expr: string) =>
    stash(expr, false),
  );
  processed = processed.replace(
    /(^|[^\\$])\$(?!\s)([^$\n]+?)(?<!\s)\$(?!\d)/g,
    (match, prefix: string, expr: string) => {
      if (/^\d+(?:[.,]\d+)?$/.test(expr.trim())) {
        return match;
      }
      return `${prefix}${stash(expr, false)}`;
    },
  );

  processed = processed.replace(
    /@@LETCODE_CODE_(\d+)@@/g,
    (_, rawIdx: string) => codeTokens[Number(rawIdx)] ?? "",
  );

  return { source: processed, placeholders };
}

export function createMarkdownRenderer(copyLabel: string): Marked {
  return new Marked({
    gfm: true,
    breaks: false,
    renderer: {
      code({ text, lang }: Tokens.Code): string {
        const normalized = (lang ?? "").trim().split(/\s+/)[0]?.toLowerCase() ?? "";
        const highlighted =
          normalized && hljs.getLanguage(normalized)
            ? hljs.highlight(text, { language: normalized, ignoreIllegals: true }).value
            : escapeHtml(text);
        const cls = normalized ? `language-${escapeHtml(normalized)} hljs` : "hljs";
        const displayLang = escapeHtml(normalized || "text");
        const safeCopy = escapeHtml(copyLabel);
        return `<div class="code-block"><div class="code-block-header"><span class="code-block-lang">${displayLang}</span><button type="button" class="code-copy-btn" data-copy-code="1">${safeCopy}</button></div><pre><code class="${cls}">${highlighted}</code></pre></div>`;
      },
      table(token: Tokens.Table): string {
        return `<div class="overflow-x-auto">${Renderer.prototype.table.call(this, token)}</div>`;
      },
    },
  });
}

export function splitMarkdownBlocks(source: string): string[] {
  if (!source) {
    return [];
  }
  const lines = source.split("\n");
  const blocks: string[] = [];
  let current: string[] = [];
  let fenceChar = "";
  let fenceLen = 0;
  let inDisplayMath = false;

  for (const line of lines) {
    const trimmed = line.trimStart();
    const fenceMatch = /^(`{3,}|~{3,})/.exec(trimmed);
    if (fenceMatch && !inDisplayMath) {
      const marker = fenceMatch[1];
      if (!fenceChar) {
        fenceChar = marker[0];
        fenceLen = marker.length;
      } else if (
        marker[0] === fenceChar &&
        marker.length >= fenceLen &&
        trimmed.slice(marker.length).trim() === ""
      ) {
        fenceChar = "";
        fenceLen = 0;
      }
    } else if (!fenceChar && trimmed.trim() === "$$") {
      inDisplayMath = !inDisplayMath;
    }

    if (!fenceChar && !inDisplayMath && line.trim() === "") {
      if (current.length > 0) {
        blocks.push(current.join("\n"));
        current = [];
      }
      continue;
    }

    current.push(line);
  }

  if (current.length > 0) {
    blocks.push(current.join("\n"));
  }

  return blocks;
}

export function renderMarkdownBlock(block: string, copyLabel: string): DocumentFragment {
  const { source, placeholders } = extractMathOutsideCode(block);
  const rendered = createMarkdownRenderer(copyLabel).parse(source, { async: false });
  let html = typeof rendered === "string" ? rendered : "";
  if (placeholders.length > 0) {
    html = html.replace(
      /@@LETCODE_MATH_(\d+)@@/g,
      (_, rawIdx: string) => placeholders[Number(rawIdx)] ?? "",
    );
  }
  return DOMPurify.sanitize(html, {
    RETURN_DOM_FRAGMENT: true,
    ADD_ATTR: ["data-copy-code", "aria-hidden", "style", "xmlns"],
    ADD_TAGS: [
      "math",
      "semantics",
      "mrow",
      "mi",
      "mo",
      "mn",
      "msup",
      "msub",
      "msubsup",
      "mfrac",
      "msqrt",
      "mroot",
      "mover",
      "munder",
      "munderover",
      "mtable",
      "mtr",
      "mtd",
      "mtext",
      "mspace",
      "mpadded",
      "mphantom",
      "menclose",
      "annotation",
    ],
  });
}
