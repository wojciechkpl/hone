import { readFileSync } from "node:fs";
import { join } from "node:path";
import { inflateSync } from "node:zlib";
import { describe, expect, it } from "vitest";

const ROOT = join(import.meta.dirname, "..");
const PUBLIC = join(ROOT, "public");

type Icon = { src: string; sizes: string; type?: string; purpose?: string };

function manifestIcons(): Icon[] {
  return JSON.parse(readFileSync(join(PUBLIC, "manifest.json"), "utf8")).icons as Icon[];
}

function pngSize(file: string): { w: number; h: number } {
  const b = readFileSync(file);
  const sig = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
  sig.forEach((v, i) => expect(b[i]).toBe(v));
  expect(b.subarray(12, 16).toString("ascii")).toBe("IHDR");
  return { w: b.readUInt32BE(16), h: b.readUInt32BE(20) };
}

function fileFor(src: string): string {
  expect(src.startsWith("/ui/")).toBe(true);
  return join(PUBLIC, src.slice("/ui/".length));
}

describe("manifest icons (A2)", () => {
  it("test_manifest_when_read_every_icon_src_should_be_under_ui_and_exist_in_public", () => {
    expect(manifestIcons().length).toBeGreaterThanOrEqual(4);
    for (const ic of manifestIcons()) {
      expect(() => readFileSync(fileFor(ic.src))).not.toThrow();
    }
  });

  it("test_manifest_when_read_no_icon_should_combine_any_and_maskable", () => {
    for (const ic of manifestIcons()) {
      expect(ic.purpose ?? "any").not.toMatch(/any\s+maskable|maskable\s+any/);
    }
  });

  it("test_manifest_when_read_should_list_svg_with_purpose_any", () => {
    const svg = manifestIcons().find((i) => i.src === "/ui/favicon.svg");
    expect(svg?.purpose).toBe("any");
  });

  it.each([192, 512])(
    "test_manifest_when_read_should_have_%ipx_png_with_purpose_any_of_real_size",
    (n) => {
      const hit = manifestIcons().filter(
        (i) => i.sizes === `${n}x${n}` && i.purpose === "any" && i.src.endsWith(".png"),
      );
      expect(hit.length).toBeGreaterThanOrEqual(1);
      for (const ic of hit) expect(pngSize(fileFor(ic.src))).toEqual({ w: n, h: n });
    },
  );

  it("test_manifest_when_read_should_have_one_maskable_512_png_icon_maskable_512", () => {
    const m = manifestIcons().filter((i) => i.purpose === "maskable");
    expect(m).toHaveLength(1);
    expect(m[0]!.src).toBe("/ui/icon-maskable-512.png");
    expect(m[0]!.sizes).toBe("512x512");
    expect(pngSize(fileFor(m[0]!.src))).toEqual({ w: 512, h: 512 });
  });

  it("test_manifest_when_read_every_png_declared_size_should_match_ihdr", () => {
    const pngs = manifestIcons().filter((i) => i.src.endsWith(".png"));
    expect(pngs.length).toBeGreaterThanOrEqual(3);
    for (const ic of pngs) {
      const { w, h } = pngSize(fileFor(ic.src));
      expect(ic.sizes).toBe(`${w}x${h}`);
    }
  });
});

describe("apple-touch-icon (A2)", () => {
  it("test_index_html_should_link_apple_touch_icon", () => {
    const html = readFileSync(join(ROOT, "index.html"), "utf8");
    expect(html).toMatch(
      /<link\s+rel="apple-touch-icon"\s+href="\/ui\/apple-touch-icon\.png"\s*\/?>/,
    );
  });

  it("test_apple_touch_icon_file_should_be_180x180_png", () => {
    expect(pngSize(join(PUBLIC, "apple-touch-icon.png"))).toEqual({ w: 180, h: 180 });
  });
});

// ---------------------------------------------------------------------------
// R2: pixel checks. PNGs are non-interlaced, 8-bit RGB (type 2) or RGBA (type 6).
// ---------------------------------------------------------------------------

type Image = { w: number; h: number; px: (x: number, y: number) => [number, number, number, number] };

function decodePng(file: string): Image {
  const b = readFileSync(file);
  const w = b.readUInt32BE(16);
  const h = b.readUInt32BE(20);
  const depth = b[24]!;
  const colorType = b[25]!;
  const interlace = b[28]!;
  expect(depth).toBe(8);
  expect([2, 6]).toContain(colorType);
  expect(interlace).toBe(0);
  const bpp = colorType === 6 ? 4 : 3;

  const idat: Buffer[] = [];
  let off = 8;
  while (off < b.length) {
    const len = b.readUInt32BE(off);
    const type = b.subarray(off + 4, off + 8).toString("ascii");
    if (type === "IDAT") idat.push(b.subarray(off + 8, off + 8 + len));
    if (type === "IEND") break;
    off += 12 + len;
  }
  const raw = inflateSync(Buffer.concat(idat));
  const stride = w * bpp;
  expect(raw.length).toBe((stride + 1) * h);

  const out = Buffer.alloc(stride * h);
  for (let y = 0; y < h; y++) {
    const ft = raw[y * (stride + 1)]!;
    for (let i = 0; i < stride; i++) {
      const x = raw[y * (stride + 1) + 1 + i]!;
      const a = i >= bpp ? out[y * stride + i - bpp]! : 0;
      const up = y > 0 ? out[(y - 1) * stride + i]! : 0;
      const c = i >= bpp && y > 0 ? out[(y - 1) * stride + i - bpp]! : 0;
      let v: number;
      switch (ft) {
        case 0: v = x; break;
        case 1: v = x + a; break;
        case 2: v = x + up; break;
        case 3: v = x + ((a + up) >> 1); break;
        case 4: {
          const p = a + up - c;
          const pa = Math.abs(p - a);
          const pb = Math.abs(p - up);
          const pc = Math.abs(p - c);
          v = x + (pa <= pb && pa <= pc ? a : pb <= pc ? up : c);
          break;
        }
        default: throw new Error(`bad filter ${ft}`);
      }
      out[y * stride + i] = v & 0xff;
    }
  }
  return {
    w,
    h,
    px: (x, y) => {
      const o = y * stride + x * bpp;
      return [out[o]!, out[o + 1]!, out[o + 2]!, bpp === 4 ? out[o + 3]! : 255];
    },
  };
}

const hex = (p: [number, number, number, number]) =>
  "#" + p.slice(0, 3).map((v) => v.toString(16).padStart(2, "0")).join("");

const PNG_FILES = ["apple-touch-icon.png", "icon-192.png", "icon-512.png", "icon-maskable-512.png"];

describe("icon pixels (R2)", () => {
  it("test_decoder_when_reading_every_icon_should_match_ihdr_dimensions", () => {
    for (const name of PNG_FILES) {
      const img = decodePng(join(PUBLIC, name));
      expect(img.px(0, 0)).toHaveLength(4);
      expect(img.w).toBeGreaterThan(0);
    }
  });

  it("test_maskable_icon_when_outside_central_80_percent_should_be_opaque_1a1a1a", () => {
    const img = decodePng(join(PUBLIC, "icon-maskable-512.png"));
    const lo = Math.floor(img.w * 0.1);
    const hi = Math.ceil(img.w * 0.9);
    const bad: string[] = [];
    for (let y = 0; y < img.h; y++) {
      for (let x = 0; x < img.w; x++) {
        if (x >= lo && x < hi && y >= lo && y < hi) continue;
        const p = img.px(x, y);
        if (hex(p) !== "#1a1a1a" || p[3] !== 255) {
          bad.push(`${x},${y}=${hex(p)}/${p[3]}`);
          if (bad.length >= 5) break;
        }
      }
      if (bad.length >= 5) break;
    }
    expect(bad).toEqual([]);
  });

  it("test_maskable_icon_when_reading_centre_pixel_should_not_be_background", () => {
    const img = decodePng(join(PUBLIC, "icon-maskable-512.png"));
    const p = img.px(img.w >> 1, img.h >> 1);
    expect(hex(p)).not.toBe("#1a1a1a");
  });

  it.each(PNG_FILES)("test_icon_%s_should_have_more_than_one_colour", (name) => {
    const img = decodePng(join(PUBLIC, name));
    const seen = new Set<string>();
    for (let y = 0; y < img.h && seen.size < 2; y++) {
      for (let x = 0; x < img.w && seen.size < 2; x++) seen.add(img.px(x, y).join(","));
    }
    expect(seen.size).toBeGreaterThan(1);
  });

  it("test_apple_touch_icon_should_have_no_alpha_below_255", () => {
    const img = decodePng(join(PUBLIC, "apple-touch-icon.png"));
    let transparent = 0;
    for (let y = 0; y < img.h; y++) {
      for (let x = 0; x < img.w; x++) if (img.px(x, y)[3] < 255) transparent++;
    }
    expect(transparent).toBe(0);
  });

  it("test_apple_touch_icon_when_reading_corners_should_be_solid_15171c", () => {
    const img = decodePng(join(PUBLIC, "apple-touch-icon.png"));
    for (const [x, y] of [
      [0, 0],
      [img.w - 1, 0],
      [0, img.h - 1],
      [img.w - 1, img.h - 1],
    ] as const) {
      expect(hex(img.px(x, y))).toBe("#15171c");
    }
  });
});

