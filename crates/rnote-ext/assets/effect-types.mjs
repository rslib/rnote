// Writes effect.d.ts: the declarations that effect-entry.js reaches, as modules of one file.
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import ts from "typescript";

const dist = resolve("node_modules/effect/dist");
const entry = readFileSync("effect-entry.js", "utf8");
const wanted = [...entry.matchAll(/^\s+(\w+),$/gm)].map((m) => m[1]);
const functions = ["flow", "pipe"];
const namespaces = wanted.filter((name) => !functions.includes(name));

const idOf = (file) => `effect-types/${relative(dist, file).replace(/\.d\.ts$/, "")}`;
const seen = new Map();

/** Keeps the first paragraph of a doc comment, which an editor shows on hover. */
function short(comment) {
  if (!comment.startsWith("/**")) return "";
  const lines = comment.slice(3, -2).split("\n").map((l) => l.replace(/^\s*\* ?/, "").trim());
  while (lines.length && !lines[0]) lines.shift();
  const end = lines.findIndex((l) => !l || l.startsWith("@") || l.startsWith("**"));
  const text = lines.slice(0, end < 0 ? undefined : end).join(" ");
  return text ? `/** ${text} */` : "";
}

function add(file) {
  if (seen.has(file)) return;
  seen.set(file, "");
  const text = readFileSync(file, "utf8");
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true);
  const edits = [];
  const link = (literal) => {
    const name = literal.text;
    const base = name.startsWith(".") ? resolve(dirname(file), name) : name.startsWith("effect/") ? join(dist, name.slice(7)) : null;
    if (!base) throw new Error(`${file} imports ${name}`);
    const target = `${base.replace(/\.(ts|js)$/, "")}.d.ts`;
    add(target);
    edits.push([literal.getStart(), literal.end, JSON.stringify(idOf(target))]);
  };
  const visit = (node) => {
    if ((ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) && node.moduleSpecifier) link(node.moduleSpecifier);
    if (ts.isImportTypeNode(node)) link(node.argument.literal);
    if (ts.isModuleDeclaration(node) && ts.isStringLiteral(node.name)) link(node.name);
    if (node.kind === ts.SyntaxKind.DeclareKeyword && node.parent.parent === source && node.parent.name?.text !== "global") {
      edits.push([node.getStart(), node.end, ""]);
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  const comments = new Map();
  const collect = (node) => {
    // A doc comment is a node too, but its text is not code.
    if (ts.isJSDoc(node)) return;
    const before = ts.getLeadingCommentRanges(text, node.pos) ?? [];
    const after = ts.getTrailingCommentRanges(text, node.end) ?? [];
    for (const { pos, end } of [...before, ...after]) comments.set(pos, end);
    node.getChildren(source).forEach(collect);
  };
  collect(source);
  for (const [pos, end] of comments) edits.push([pos, end, short(text.slice(pos, end))]);
  let out = text;
  for (const [from, to, by] of edits.sort((a, b) => b[0] - a[0])) out = out.slice(0, from) + by + out.slice(to);
  seen.set(file, out.replace(/[ \t]+$/gm, "").replace(/\n{2,}/g, "\n").trim());
}

const fileOf = (name) => join(dist, `${name}.d.ts`);
namespaces.forEach((name) => add(fileOf(name)));
add(fileOf("Function"));
const { version } = JSON.parse(readFileSync("node_modules/effect/package.json", "utf8"));
const module = (id, body) => `declare module "${id}" {\n${body}\n}\n`;
const index = [
  ...namespaces.map((name) => `export * as ${name} from "${idOf(fileOf(name))}";`),
  `export { ${functions.join(", ")} } from "${idOf(fileOf("Function"))}";`,
].join("\n");
writeFileSync(
  "effect.d.ts",
  `// The types of effect@${version} (MIT license).\n/// <reference lib="esnext.disposable" />\n` +
    [module("effect", index), ...[...seen].map(([file, body]) => module(idOf(file), body))].join(""),
);
console.log(seen.size, "modules");
