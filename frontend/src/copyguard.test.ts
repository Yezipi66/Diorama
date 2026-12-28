// 文案门禁：把正式用语规则变成 npm test 会执行的断言。
//
// 背景：规范只写在文档和记忆里时，回潮不会被任何自动流程发现。这个文件照
// crates/dio_core/tests/no_legacy_spelling.rs 的模式，把「写过的规范」变成
// 「每次测试都会检查的事实」。CI 的 frontend job 跑 npm test，所以门禁自动生效。
//
// 文案门禁：copyguard.baseline.json 当前为空，BASELINE_LIMIT = 0（零容忍）。
// 门禁不允许任何违规；baseline 只允许缩小，不允许新增。清理存量必须同步调小
// BASELINE_LIMIT。不允许靠删断言或放宽规则变绿。
//
// @ts-expect-error type error without @types/node package
import fs from "node:fs";
// @ts-expect-error type error without @types/node package
import path from "node:path";
import { describe, it, expect } from "vitest";
import baselineJson from "./copyguard.baseline.json";
import { RULES, kindsOf } from "./copyRules";
// 空基线会被 TS 推断成 never[]，显式标注元素类型。
const baseline: Array<{ file: string; text: string; kinds: string[] }> =
  baselineJson as Array<{ file: string; text: string; kinds: string[] }>;

// @ts-expect-error type error without @types/node package
const SRC = path.resolve(process.cwd(), "src");
const BASELINE_LIMIT = 0;

interface CopyItem {
  file: string;
  text: string;
  kinds: string[];
}

const HAN = /[\u4e00-\u9fff]/;
const CODE = /=>|\bconst\b|\breturn\b|\bexport\b|\bimport\b|;[ \t]*\n|function |useState\(|set[A-Z]\w+\(|<[A-Z]/;
const INTERP = /\{[^{}]{1,40}\}/g;

function stripComments(src: string): string {
  let out = "";
  let i = 0;
  let state: "none" | "line" | "block" | string = "none";
  while (i < src.length) {
    const c = src[i];
    const next = src[i + 1] ?? "";
    if (state === "none") {
      if (c === "/" && next === "/") {
        state = "line";
        out += "  ";
        i += 2;
        continue;
      }
      if (c === "/" && next === "*") {
        state = "block";
        out += "  ";
        i += 2;
        continue;
      }
      if (c === '"' || c === "'" || c === "`") state = "str:" + c;
      out += c;
      i += 1;
      continue;
    }
    if (state === "line") {
      if (c === "\n") {
        state = "none";
        out += "\n";
      } else out += " ";
      i += 1;
      continue;
    }
    if (state === "block") {
      if (c === "*" && next === "/") {
        state = "none";
        out += "  ";
        i += 2;
        continue;
      }
      out += c === "\n" ? "\n" : " ";
      i += 1;
      continue;
    }
    const quote = state.slice(4);
    if (c === "\\") {
      out += c + (src[i + 1] ?? "");
      i += 2;
      continue;
    }
    if (c === quote) state = "none";
    out += c;
    i += 1;
  }
  return out;
}

function acceptable(text: string): boolean {
  if (!HAN.test(text) || text.length < 2 || text.length > 220) return false;
  if (CODE.test(text)) return false;
  const stripped = text.replace(INTERP, "");
  if (!HAN.test(stripped)) return false;
  if (stripped.includes("{") || stripped.includes("}")) return false;
  return true;
}

function walk(dir: string, out: string[]): string[] {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === "fixtures" || entry.name === "mock") continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walk(full, out);
    else if (
      /\.tsx?$/.test(entry.name) &&
      !entry.name.includes(".test.") &&
      // `types.ts` 是数据契约，字段标签不是文案；`copyRules.ts` 每一行都是
      // 规则字面量，被自己的正则扫一遍会全中。
      entry.name !== "types.ts" &&
      entry.name !== "copyRules.ts"
    )
      out.push(full);
  }
  return out;
}

function collect(): CopyItem[] {
  const files = walk(SRC, []);
  if (files.length < 50) throw new Error(`只扫到 ${files.length} 个文件，门禁失效`);
  scannedFiles = files.length;
  const seen = new Set<string>();
  const out: CopyItem[] = [];
  for (const file of files) {
    const clean = stripComments(fs.readFileSync(file, "utf8"));
    const rel = path.relative(SRC, file).split(path.sep).join("/");
    for (const match of clean.matchAll(/>([^<>]*)</g)) {
      const text = match[1].trim();
      if (!acceptable(text) || seen.has(text)) continue;
      seen.add(text);
      const kinds = kindsOf(text);
      if (kinds.length) out.push({ file: rel, text, kinds });
    }
    for (const match of clean.matchAll(/(["'`])((?:\\.|(?!\1)[^\\])*)\1/g)) {
      const text = match[2].trim();
      if (!acceptable(text) || seen.has(text)) continue;
      if (/^(import|export|from|const|let|var|return|function|interface|type)\b/.test(text)) continue;
      seen.add(text);
      const kinds = kindsOf(text);
      if (kinds.length) out.push({ file: rel, text, kinds });
    }
  }
  return out;
}

const key = (item: { file: string; text: string }) => `${item.file}|${item.text}`;

let scannedFiles = 0;

describe("前端文案门禁", () => {
  const actual = collect();
  const allowed = new Set(baseline.map(key));
  const present = new Set(actual.map(key));

  it("规则表还在，且没有重名", () => {
    // 规则表收成一份之后，只有这一条能证明它没被掏空。空表会让两层门禁
    // 同时变绿，而变绿的理由是「没有规则」—— 那是门禁最坏的失败方式。
    expect(RULES.length).toBeGreaterThanOrEqual(16);
    expect(new Set(RULES.map((rule) => rule.name)).size).toBe(RULES.length);
  });

  it("鸡汤腔规则抓营销腔、放过正常用法", () => {
    // UI 第二守则 #4。正例是规则要抓的腔调，反例是今天文案里真实存在的正常词。
    for (const bad of ["一键开启智能模型发现之旅", "赋能每一次创作", "尽情探索", "无缝衔接", "轻松上手"]) {
      expect(kindsOf(bad).length, bad).toBeGreaterThan(0);
    }
    for (const ok of ["轻松、悬疑、史诗、日常", "开启后，选中的角色在详情区铺一层立绘。", "获取模型列表"]) {
      expect(kindsOf(ok), ok).toEqual([]);
    }
  });

  it("门禁扫描到真实源码", () => {
    // 扫的是文件数，不是违规数——违规清零后这条仍要能证明门禁不是空跑。
    expect(scannedFiles).toBeGreaterThan(50);
  });

  it("没有新增违规文案", () => {
    const unexpected = actual.filter((item) => !allowed.has(key(item)));
    expect(unexpected.map((item) => `${item.file}: ${item.text} [${item.kinds.join("+")}]`)).toEqual([]);
  });

  it("存量清单与实际逐条对齐", () => {
    const stale = baseline.filter((item) => !present.has(key(item)));
    expect(stale.map((item) => `${item.file}: ${item.text}`)).toEqual([]);
  });

  it("存量只减不增", () => {
    expect(baseline.length).toBeLessThanOrEqual(BASELINE_LIMIT);
  });
});
