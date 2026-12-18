#!/usr/bin/env node
/**
 * `kalque-mcp` / `npx kalque-mcp` — 4-tool stdio JSON-RPC 2.0 MCP server powered by `wasm/kalque.wasm`.
 */
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, extname } from "node:path";
import { performance } from "node:perf_hooks";
import { createInterface } from "node:readline";
import { loadKalque } from "../lib/index.mjs";

const pkg = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf-8"));
const kalque = await loadKalque();
const session = kalque.createSession();
const specPipe = kalque.spec();

const MIME_BY_EXT = {
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  webp: "image/webp",
};

function toolsSchema() {
  return [
    {
      name: "eval",
      description: `Run Kalque-Pipe (strict=true auto-rolls back; 6 lints; out[] exports .png/.jpg/.webp/.psd/.psb/.svg + inline image).\n${specPipe}`,
      inputSchema: {
        type: "object",
        properties: {
          code: { type: "string" },
          strict: { type: "boolean" },
          annotate: { type: "boolean" },
          quality: { type: "integer" },
          out: { type: "array", items: { type: "string" } },
        },
        required: ["code"],
      },
      annotations: {
        readOnlyHint: false,
        destructiveHint: true,
        idempotentHint: false,
        openWorldHint: false,
      },
    },
    {
      name: "inspect",
      description: "Read-only operator catalog (`topic='all'`), progressive topic spec, single-operator signature (`op`), or scene/layer lint report.",
      inputSchema: {
        type: "object",
        properties: {
          topic: {
            type: "string",
            enum: ["all", "ops", "fonts", "blend", "color", "adj", "vmask", "select", "warp", "text", "mask", "group", "paint", "psd", "io", "fx"],
            description: "Pass 'all' for full 105-operator catalog, 'fonts' for available system fonts, or a domain topic.",
          },
          filter: {
            type: "string",
            description: "Optional substring or |-separated filter when topic='fonts' (e.g. 'cjk', 'serif', 'kai|song').",
          },
          op: { type: "string", description: "Exact signature lookup for any single operator (e.g. 'fx_stroke', 'adj_curves')." },
          layer: { type: "string" },
          lint: { type: "boolean" },
        },
      },
      annotations: {
        readOnlyHint: true,
        destructiveHint: false,
        idempotentHint: true,
        openWorldHint: false,
      },
    },
    {
      name: "tx",
      description: "O(1) CoW snapshot state control.",
      inputSchema: {
        type: "object",
        properties: {
          action: { type: "string", enum: ["checkpoint", "rollback", "undo", "reset"] },
          tag: { type: "string" },
        },
        required: ["action"],
      },
      annotations: {
        readOnlyHint: false,
        destructiveHint: true,
        idempotentHint: false,
        openWorldHint: false,
      },
    },
    {
      name: "export",
      description: "Export scene to .png, .jpg/.jpeg, .webp, layered .psd / 64-bit .psb, .gbr, or .svg.",
      inputSchema: {
        type: "object",
        properties: {
          paths: { type: "array", items: { type: "string" } },
          quality: { type: "integer" },
          annotate: { type: "boolean" },
        },
        required: ["paths"],
      },
      annotations: {
        readOnlyHint: false,
        destructiveHint: true,
        idempotentHint: true,
        openWorldHint: false,
      },
    },
  ];
}

function mcpOk(text, imageBlocks = []) {
  return {
    isError: false,
    content: [{ type: "text", text }, ...imageBlocks],
  };
}

function mcpErr(msg) {
  return {
    isError: true,
    content: [{ type: "text", text: String(msg) }],
  };
}

function callTool(name, args = {}) {
  try {
    if (name === "eval") {
      if (typeof args.code !== "string") return mcpErr("Missing required 'code'");
      const strict = args.strict ?? true;
      const annotate = args.annotate ?? false;
      const quality = args.quality ?? 90;
      const t0 = performance.now();
      let summary = session.eval(args.code, { strict });
      summary = summary.replace("0.0ms", `${(performance.now() - t0).toFixed(1)}ms`);
      const imgBlocks = [];
      if (Array.isArray(args.out)) {
        for (const p of args.out) {
          const dir = dirname(p);
          if (dir && dir !== ".") mkdirSync(dir, { recursive: true });
          const ext = extname(p).replace(/^\./, "").toLowerCase();
          const bytes = session.exportBytes(ext, { annotate, quality });
          writeFileSync(p, bytes);
          summary += `\nout: ${p} (${Math.round(bytes.byteLength / 1024)}KB)`;
          if (MIME_BY_EXT[ext]) {
            imgBlocks.push({
              type: "image",
              data: Buffer.from(bytes).toString("base64"),
              mimeType: MIME_BY_EXT[ext],
            });
          }
        }
      }
      return mcpOk(summary, imgBlocks);
    }
    if (name === "inspect") {
      if (args.op) return mcpOk(kalque.spec(args.op, false));
      if (args.topic) {
        const q =
          String(args.topic).toLowerCase() === "fonts" && args.filter
            ? `fonts:${args.filter}`
            : args.topic;
        return mcpOk(kalque.spec(q, false));
      }
      return mcpOk(session.inspect(args.layer ?? ""));
    }
    if (name === "tx") {
      return mcpOk(session.tx(args.action ?? "", args.tag ?? "default"));
    }
    if (name === "export") {
      const annotate = args.annotate ?? false;
      const quality = args.quality ?? 90;
      const imgBlocks = [];
      const lines = [];
      for (const p of args.paths ?? []) {
        const dir = dirname(p);
        if (dir && dir !== ".") mkdirSync(dir, { recursive: true });
        const ext = extname(p).replace(/^\./, "").toLowerCase();
        const bytes = session.exportBytes(ext, { annotate, quality });
        writeFileSync(p, bytes);
        lines.push(`exported ${p} (${bytes.byteLength} bytes)`);
        if (MIME_BY_EXT[ext]) {
          imgBlocks.push({
            type: "image",
            data: Buffer.from(bytes).toString("base64"),
            mimeType: MIME_BY_EXT[ext],
          });
        }
      }
      return mcpOk(lines.join("\n"), imgBlocks);
    }
    return mcpErr(`Unknown tool '${name}'`);
  } catch (err) {
    return mcpErr(err.message);
  }
}

const rl = createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  let req;
  try {
    req = JSON.parse(trimmed);
  } catch (err) {
    process.stdout.write(
      JSON.stringify({ jsonrpc: "2.0", id: null, error: { code: -32700, message: err.message } }) + "\n"
    );
    return;
  }
  if (req.id === undefined || String(req.method || "").startsWith("notifications/")) return;

  let result;
  if (req.method === "initialize") {
    result = {
      protocolVersion: "2025-06-18",
      capabilities: { tools: {} },
      serverInfo: { name: "kalque-mcp", version: pkg.version },
    };
  } else if (req.method === "ping") {
    result = {};
  } else if (req.method === "tools/list") {
    result = { tools: toolsSchema() };
  } else if (req.method === "tools/call") {
    const p = req.params ?? {};
    result = callTool(p.name, p.arguments ?? {});
  } else {
    process.stdout.write(
      JSON.stringify({
        jsonrpc: "2.0",
        id: req.id,
        error: { code: -32601, message: `Method not found: ${req.method}` },
      }) + "\n"
    );
    return;
  }
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: req.id, result }) + "\n");
});
