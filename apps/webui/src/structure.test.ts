import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { describe, expect, it } from "vitest";

const SRC = join(import.meta.dirname);

function walk(dir: string): string[] {
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) out.push(...walk(p));
    else out.push(p);
  }
  return out;
}

const rel = (p: string) => relative(SRC, p).split(sep).join("/");
const isTest = (p: string) => /\.test\.(ts|tsx)$/.test(p);
const isCode = (p: string) => /\.(ts|tsx|js|jsx|mjs)$/.test(p);

/** Drop `//` and block comments, leaving string literals alone. */
function stripComments(src: string): string {
  let out = "";
  let i = 0;
  while (i < src.length) {
    const c = src[i]!;
    const n = src[i + 1];
    if (c === "/" && n === "/") {
      while (i < src.length && src[i] !== "\n") i++;
    } else if (c === "/" && n === "*") {
      i += 2;
      while (i < src.length && !(src[i] === "*" && src[i + 1] === "/")) i++;
      i += 2;
    } else if (c === '"' || c === "'" || c === "`") {
      const q = c;
      out += c;
      i++;
      while (i < src.length && src[i] !== q) {
        if (src[i] === "\\") {
          out += src[i]!;
          i++;
        }
        out += src[i] ?? "";
        i++;
      }
      out += q;
      i++;
    } else {
      out += c;
      i++;
    }
  }
  return out;
}

const scanned = walk(SRC)
  .filter(isCode)
  .filter((p) => !isTest(p))
  .filter((p) => rel(p) !== "lib/api.ts");

const FETCH = /\bfetch\b/;
const TRANSPORT = /\b(EventSource|XMLHttpRequest|WebSocket|sendBeacon)\b/;

describe("stripComments helper", () => {
  it("test_strip_comments_should_remove_line_and_block_comments", () => {
    expect(stripComments("a // fetch\nb /* EventSource */ c")).toBe("a \nb  c");
  });
  it("test_fetch_pattern_should_not_match_refetch_or_prefetch", () => {
    expect(FETCH.test("refetch()")).toBe(false);
    expect(FETCH.test("prefetch")).toBe(false);
    expect(FETCH.test("const f = fetch;")).toBe(true);
    expect(FETCH.test("window.fetch(x)")).toBe(true);
  });
});

describe("structural checks (A1, R2)", () => {
  it("test_scan_when_walking_src_should_cover_a_meaningful_set_of_files", () => {
    expect(scanned.map(rel)).toContain("lib/sse.ts");
    expect(scanned.length).toBeGreaterThan(10);
  });

  it("test_no_fetch_word_outside_api_ts_when_comments_stripped_should_find_none", () => {
    const offenders = scanned
      .filter((p) => FETCH.test(stripComments(readFileSync(p, "utf8"))))
      .map(rel);
    expect(offenders).toEqual([]);
  });

  it("test_no_other_transport_outside_api_ts_when_comments_stripped_should_find_none", () => {
    const offenders = scanned
      .filter((p) => TRANSPORT.test(stripComments(readFileSync(p, "utf8"))))
      .map(rel);
    expect(offenders).toEqual([]);
  });

  it("test_no_daemon_url_override_when_scanning_src_should_find_none", () => {
    const offenders = walk(SRC)
      .filter((p) => !isTest(p))
      .filter((p) => readFileSync(p, "utf8").includes("daemonUrlOverride"))
      .map(rel);
    expect(offenders).toEqual([]);
  });

  it("test_db_ts_should_not_import_settings_so_the_token_never_reaches_indexeddb", () => {
    const text = stripComments(readFileSync(join(SRC, "lib/db.ts"), "utf8"));
    expect(text).not.toMatch(/from\s+["'][^"']*settings["']/);
    expect(text).not.toMatch(/import\s*\(\s*["'][^"']*settings["']/);
  });
});
