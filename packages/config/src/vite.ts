import { rmSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import type { Plugin, PluginOption, UserConfig } from "vite";

export interface RightkitViteOptions {
  /** Dev-server port. */
  port: number;
  /** Fail instead of sliding to the next port (Tauri dev pins the port). Default true. */
  strictPort?: boolean;
  /** Dev-server host. Default "127.0.0.1". */
  host?: string;
  /** Host plugins, e.g. `[react(), tailwindcss()]`. */
  plugins?: PluginOption[];
  /** Extra watcher ignores on top of the audit/cache/target/dist defaults. */
  watchIgnored?: string[];
  /** Build target. Default "es2022". */
  buildTarget?: string;
  /**
   * Browser-QA mode: pre-bundle only these entries and skip dependency discovery, so the dev
   * server never re-optimises (and reloads) mid-journey.
   */
  qa?: { include: string[] } | false;
}

/** Watcher ignores every desktop app shares: QA output, caches, Rust targets and build output. */
export const DEFAULT_WATCH_IGNORED: readonly string[] = [
  "**/.audit/**",
  "**/.cache/**",
  "**/target/**",
  "**/src-tauri/target/**",
  "**/dist/**",
];

/**
 * The one web QA switch (rightkit#1480): `__RIGHTKIT_QA__`, a boolean Vite `define`. It is `true` only when the development lane
 * produced the bundle (`right-release dev` sets RIGHTKIT_BUILD_MODE=dev in the environment of every command it runs) and `false`
 * otherwise, so a release bundle constant-folds every `if (__RIGHTKIT_QA__)` branch away. QA code inside such a branch carries the
 * fixed string `RIGHTKIT-QA-WEB-COMPILED`; `right-release` refuses a release bundle that contains the string, the define or a retired
 * per-app flag, and checks in the dev lane that the web and native (`qa-native`) halves are produced together. Declare it for
 * TypeScript with `declare const __RIGHTKIT_QA__: boolean;`.
 *
 * ADR-0005 revision 6 (accepted 2026-12-04): there is one build and no dev lane, so nothing sets RIGHTKIT_BUILD_MODE=dev for a
 * package any more and this define is `false` in every build. It stays so that existing `if (__RIGHTKIT_QA__)` branches keep
 * compiling away; each such branch is to be deleted or made unconditional (the ADR's A-4), and then this define goes too.
 */
export function rightkitQaDefine(env: Record<string, string | undefined> = process.env): { __RIGHTKIT_QA__: string } {
  return { __RIGHTKIT_QA__: JSON.stringify(env.RIGHTKIT_BUILD_MODE === "dev") };
}

/** The Vite settings the desktop apps share. Spread the result into `defineConfig`. */
export function rightkitViteConfig(options: RightkitViteOptions): UserConfig {
  const qa = options.qa || undefined;
  return {
    plugins: options.plugins ?? [],
    clearScreen: false,
    define: rightkitQaDefine(),
    ...(qa
      ? {
          optimizeDeps: {
            noDiscovery: true,
            include: qa.include,
            entries: [],
            holdUntilCrawlEnd: false,
          },
        }
      : {}),
    build: { target: options.buildTarget ?? "es2022" },
    server: {
      host: options.host ?? "127.0.0.1",
      port: options.port,
      strictPort: options.strictPort ?? true,
      watch: { ignored: [...DEFAULT_WATCH_IGNORED, ...(options.watchIgnored ?? [])] },
    },
  };
}

/**
 * KaTeX's stylesheet lists `.woff2`, `.woff` and `.ttf` for every face. WKWebView and WebView2 both
 * take the first (`woff2`) source, so the fallbacks were never fetched but still shipped (~880 KB).
 * Drop them before `vite:css` resolves the `url()`s, so only the woff2 files are emitted.
 */
export function katexWoff2Only(): Plugin {
  return {
    name: "katex-woff2-only",
    enforce: "pre",
    transform(code, id) {
      if (!/[\\/]katex[\\/]dist[\\/]katex(?:\.min)?\.css(?:\?|$)/.test(id)) return null;
      const transformed = code.replace(
        /,\s*url\([^)]*\.(?:woff|ttf)\)\s*format\((["'])(?:woff|truetype)\1\)/g,
        "",
      );
      if (/\.(?:woff|ttf)\)/.test(transformed)) {
        this.error(
          "KaTeX CSS still references .woff/.ttf fonts after stripping; update the pattern.",
        );
      }
      return transformed === code ? null : { code: transformed, map: null };
    },
  };
}

export interface ThemeBootAssetOptions {
  /** The pre-paint script source, built by the app from its own theme package. */
  source: string;
  /** Where the script is served in dev and emitted in a build. Default "/theme-boot.js". */
  urlPath?: string;
}

/**
 * Serves a pre-paint theme script at `urlPath` in dev (from memory) and emits it as a build asset of
 * the same name. The page loads it as an external script because the CSP forbids inline scripts, so
 * the app's theme hint is never hand-copied.
 */
export function themeBootAsset(options: ThemeBootAssetOptions): Plugin {
  const urlPath = options.urlPath ?? "/theme-boot.js";
  const fileName = urlPath.replace(/^\/+/, "");
  const source = options.source;
  return {
    name: "rightkit-theme-boot",
    configureServer(server) {
      server.middlewares.use(urlPath, (_request, response) => {
        response.setHeader("Content-Type", "text/javascript");
        response.end(source);
      });
    },
    generateBundle() {
      this.emitFile({ type: "asset", fileName, source });
    },
  };
}

export interface DropBuildFolderOptions {
  /** A folder under the build output directory, deleted after the bundle is written, e.g. "qa". */
  folder: string;
}

/**
 * Deletes `folder` from the build output after the bundle is written. Vite copies all of `public` into
 * the build, so a folder that only a QA journey reads is removed here and a release bundle carries no
 * QA asset. Runs in builds only.
 */
export function dropBuildFolder(options: DropBuildFolderOptions): Plugin {
  let target = "";
  return {
    name: "rightkit-drop-build-folder",
    apply: "build",
    enforce: "post",
    configResolved(config) {
      target = resolve(config.root, config.build.outDir, options.folder);
    },
    closeBundle() {
      rmSync(target, { recursive: true, force: true });
    },
  };
}

/**
 * Aliases Node's bare `stream` to the browser shim compiled beside this file (`browser-stream-shim.js`).
 * jszip's browser bundle requires `stream` through its browserify map, so a Vite bundle needs this alias.
 */
export function nodeStreamAlias(): { find: string; replacement: string } {
  return { find: "stream", replacement: fileURLToPath(new URL("./browser-stream-shim.js", import.meta.url)) };
}
