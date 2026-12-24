import { mkdirSync, readFileSync, readdirSync, writeFileSync, existsSync } from "node:fs";
import { dirname, extname, join, resolve } from "node:path";
import { parseBrand, type BrandFile } from "./brand.js";
import { checkBrandContrast, checkGeneratedCss, checkSuiteDefaults, scanHardcodedColors, type ContrastReport, type ScanOptions, type TokenFinding } from "./check.js";
import { generateCss, type CssFormat } from "./css.js";

export function readBrand(path: string): BrandFile {
  return parseBrand(JSON.parse(readFileSync(path, "utf8")));
}

/** GenRight's logo invariant: the master SVG must carry the approved brand colour as a fill. */
export function checkLogo(brandPath: string, brand: BrandFile): string[] {
  const master = brand.logo?.master;
  if (!master) return [];
  const file = resolve(dirname(brandPath), "..", "..", master);
  const candidates = [resolve(dirname(brandPath), master), file];
  const found = candidates.find((p) => existsSync(p));
  if (!found) return [`logo master not found: ${master}`];
  const svg = readFileSync(found, "utf8").toLowerCase();
  return svg.includes(`fill="${brand.colors.brand.toLowerCase()}"`) ? [] : ["logo colour differs from the approved brand colour"];
}

export interface GenerateResult {
  path: string;
  changed: boolean;
  css: string;
}

/** Write the stylesheet only when bytes differ (stable mtimes for watchers). With `check`, never writes. */
export function generateFile(brandPath: string, outPath: string, options: { format?: CssFormat; check?: boolean } = {}): GenerateResult {
  const brand = readBrand(brandPath);
  const css = generateCss(brand, { format: options.format, source: brandPath.split(/[\\/]/).slice(-3).join("/") });
  const existing = existsSync(outPath) ? readFileSync(outPath, "utf8") : "";
  const changed = existing !== css;
  if (changed && !options.check) {
    mkdirSync(dirname(outPath), { recursive: true });
    writeFileSync(outPath, css);
  }
  return { path: outPath, changed, css };
}

export function checkBrandFile(brandPath: string): { brand: BrandFile; report: ContrastReport; logo: string[] } {
  const brand = readBrand(brandPath);
  return { brand, report: checkBrandContrast(brand), logo: checkLogo(brandPath, brand) };
}

export function scanFiles(files: string[], options?: ScanOptions): TokenFinding[] {
  return files.flatMap((f) => scanHardcodedColors(f, readFileSync(f, "utf8"), options));
}

export { checkGeneratedCss, checkSuiteDefaults };

/** Read a `shell.css` (from `@rightkit/react-shell`) and return its drift problems against `SUITE_DEFAULTS` and `SUITE_MOTION`. */
export function checkSuiteDefaultsFile(shellCssPath: string): string[] {
  return checkSuiteDefaults(readFileSync(shellCssPath, "utf8"));
}

export interface TreeScanOptions extends ScanOptions {
  /** Folders under the root to scan; each must exist. */
  scanRoots: string[];
  /** File extensions to read, with the dot. */
  extensions: string[];
  /** Root-relative files that are not scanned. */
  exempt?: string[];
}

export interface TreeScanReport {
  findings: TokenFinding[];
  /** Scan roots that do not exist. */
  missing: string[];
  /** Scan roots holding no file with one of the extensions: nothing under them was checked. */
  empty: string[];
}

/** `scanHardcodedColors` over source folders, skipping `node_modules`, `target` and dot folders inside them. */
export function scanHardcodedColorsInTree(root: string, options: TreeScanOptions): TreeScanReport {
  if (options.scanRoots.length === 0) throw new Error("scanRoots lists no folder to scan");
  const exempt = new Set(options.exempt ?? []);
  const report: TreeScanReport = { findings: [], missing: [], empty: [] };
  let read = 0;
  const walk = (relative: string) => {
    for (const entry of readdirSync(join(root, relative), { withFileTypes: true })) {
      const file = `${relative}/${entry.name}`;
      if (entry.isDirectory()) {
        if (entry.name !== "node_modules" && entry.name !== "target" && !entry.name.startsWith(".")) walk(file);
      } else if (options.extensions.includes(extname(entry.name))) {
        read += 1;
        if (!exempt.has(file)) report.findings.push(...scanHardcodedColors(file, readFileSync(join(root, file), "utf8"), options));
      }
    }
  };
  for (const scanRoot of options.scanRoots) {
    if (!existsSync(join(root, scanRoot))) {
      report.missing.push(scanRoot);
      continue;
    }
    const before = read;
    walk(scanRoot);
    if (read === before) report.empty.push(scanRoot);
  }
  return report;
}
