#!/usr/bin/env node
"use strict";

const { spawn } = require("node:child_process");
const path = require("node:path");

const target = `${process.platform}-${process.arch}`;
const executable = process.platform === "win32" ? "letcode.exe" : "letcode";

let binary;
try {
  binary = path.join(
    path.dirname(require.resolve(`@letr/letcode-${target}/package.json`)),
    "bin",
    executable,
  );
} catch {
  console.error(`letcode has no build for ${target}.`);
  process.exit(1);
}

const child = spawn(binary, process.argv.slice(2), { stdio: "inherit" });

child.on("error", (error) => {
  console.error(`failed to launch ${binary}: ${error.message}`);
  process.exit(1);
});

child.on("exit", (code, signal) => {
  if (signal) {
    process.kill(process.pid, signal);
    return;
  }
  process.exit(code ?? 1);
});
