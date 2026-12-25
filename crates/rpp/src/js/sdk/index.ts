/// <reference path="./bridge.d.ts" />
// The rpp plugin SDK, imported as `rpp`. Embedded in rpp and written to
// `.rpp/sdk/index.ts` by `rpp codegen`, so it always matches the running rpp.

const encoder = new TextEncoder();

const toBytes = (data: Uint8Array | string): Uint8Array =>
  typeof data === "string" ? encoder.encode(data) : data;

/** Pack metadata from the project configuration. */
export interface Pack {
  readonly name: string;
  /** A text component: a string, array, or object. */
  readonly description: string | readonly unknown[] | { readonly [key: string]: unknown };
  /** The inclusive range of supported resource pack formats. */
  readonly format: { readonly min: number; readonly max: number };
}

/** A module found by one of the plugin's `discover` patterns. */
export interface DiscoveredModule<M = Record<string, unknown>> {
  /** Source-relative path, e.g. `shop/window/main/window.ts`. */
  readonly path: string;
  /** The segment matched by the pattern's first whole `*` segment, if any. */
  readonly namespace?: string;
  /** The module namespace object. */
  readonly module: M;
}

/** Available to every handler, including processors. */
export interface Context<Options = unknown> {
  /** The plugin id. */
  readonly plugin: string;
  /** The plugin's configured options. */
  readonly options: Options;
  readonly pack: Pack;
}

/**
 * Available to the generator, `onStart` and `onFinish`. Processors do not get `discovered`,
 * because their cached results are not invalidated when discovered modules change; top-level
 * side effects of discovered modules are not tracked for processors either.
 */
export interface HookContext<Options = unknown> extends Context<Options> {
  /** Modules matched by the `discover` pattern `name`, sorted by path. Throws if undeclared. */
  discovered<M = Record<string, unknown>>(name: string): readonly DiscoveredModule<M>[];
}

/** A file in the processor phase. Assigning `path`, `bytes` or `text` modifies it. */
export interface File {
  /** Relative, forward-slash output path. */
  path: string;
  bytes: Uint8Array;
  /** `bytes` decoded (and encoded on assignment) as UTF-8. */
  text: string;
  /** Exclude the file from output; later processors do not run on it. */
  drop(): void;
}

/** Available to the generator. Every read is tracked for incremental rebuilds. */
export interface GeneratorContext<Options = unknown> extends HookContext<Options> {
  /** Processed output paths, optionally filtered by a glob. */
  files(glob?: string): string[];
  /** Raw source paths, optionally filtered by a glob. */
  sourceFiles(glob?: string): string[];
  /** A processed output file, or `undefined` if absent. */
  read(path: string): Uint8Array | undefined;
  readText(path: string): string | undefined;
  /** A raw source file, or `undefined` if absent. */
  readSource(path: string): Uint8Array | undefined;
  readSourceText(path: string): string | undefined;
  /** Add or replace an output file. */
  emit(path: string, contents: Uint8Array | string): void;
  /**
   * Add or replace `path` inside a pack overlay for the inclusive `format` range, e.g.
   * `emitOverlay({ min: 46, max: 54 }, "assets/minecraft/shaders/core/x.vsh", source)`.
   * rpp names the overlay directory and lists it in `pack.mcmeta` after the generators run.
   * Leave out `max` for "`min` and newer". The range is clipped to `pack.format`; a range
   * entirely outside it emits nothing. Where a plugin's ranges overlap, the range it first
   * emitted into last wins.
   */
  emitOverlay(
    format: { readonly min: number; readonly max?: number },
    path: string,
    contents: Uint8Array | string,
  ): void;
  /** Remove an output file. */
  remove(path: string): void;
  /** Write a file under a configured named output root outside the pack. */
  emitOutput(root: string, path: string, contents: Uint8Array | string): void;
}

export interface BuildStats {
  readonly processed: number;
  readonly cached: number;
  readonly generated: number;
  readonly dropped: number;
}

export interface Processor<Options = unknown> {
  /** Globs selecting the files this processor runs on. */
  files: string | readonly string[];
  /** Lower runs first. Defaults to 0. */
  priority?: number;
  run(ctx: Context<Options>, file: File): void | Promise<void>;
}

/** A file of the finished pack, as lint rules see it. */
export interface RuleFile {
  /** Relative, forward-slash output path, including any overlay directory. */
  readonly path: string;
  readonly bytes: Uint8Array;
  /** `bytes` decoded as UTF-8. */
  readonly text: string;
}

/** Available to lint rules. */
export interface RuleContext<Options = unknown> extends Context<Options> {
  /** Report a problem with the file. rpp adds the file's path and the rule's name. */
  report(message: string): void;
}

export interface Rule<Options = unknown> {
  /** Globs selecting the files this rule checks. They also match inside pack overlays. */
  files: string | readonly string[];
  /** The level when the project sets none in `lint.rules`. Defaults to `"warn"`. */
  level?: "off" | "warn" | "error";
  /**
   * Check one file. Results are cached until the file, the plugin or its options change.
   * Throwing reports a problem with the file at the rule's level.
   */
  check(ctx: RuleContext<Options>, file: RuleFile): void | Promise<void>;
}

export interface Plugin<Options = unknown> {
  processors?: Record<string, Processor<Options>>;
  /** Lint rules run on the finished pack. Projects configure them as `<plugin>/<rule>`. */
  rules?: Record<string, Rule<Options>>;
  generate?(ctx: GeneratorContext<Options>): void | Promise<void>;
  onStart?(ctx: HookContext<Options>): void | Promise<void>;
  onFinish?(ctx: HookContext<Options>, stats: BuildStats): void | Promise<void>;
}

/** Declare a plugin. The entry module must export the result as its default export. */
export function definePlugin<Options = unknown>(plugin: Plugin<Options>): Plugin<Options> {
  return plugin;
}

export interface ProcessRequest {
  program: string;
  args?: readonly string[];
  /** Working directory, relative to the project root. */
  cwd?: string;
  env?: Readonly<Record<string, string>>;
  stdin?: Uint8Array | string;
  timeoutMs?: number;
}

export interface ProcessResult {
  status: number;
  stdout: Uint8Array;
  stderr: string;
}

export const toml = {
  parse(text: string): unknown {
    return __rpp.call("toml.parse", { text }).value;
  },
  stringify(value: unknown): string {
    return __rpp.call("toml.stringify", { value }).value;
  },
};

const digest = (algorithm: string, data: Uint8Array | string) =>
  __rpp.call("hash", { algorithm }, toBytes(data)).value;

export const hash = {
  xxh3: (data: Uint8Array | string): string => digest("xxh3", data),
  sha256: (data: Uint8Array | string): string => digest("sha256", data),
  md5: (data: Uint8Array | string): string => digest("md5", data),
  crc32: (data: Uint8Array | string): number => digest("crc32", data),
};

const baseName = (p: string): string => p.slice(p.lastIndexOf("/") + 1);

const dotIndex = (base: string): number => {
  const dot = base.lastIndexOf(".");
  return dot > 0 ? dot : -1;
};

export const path = {
  join(...parts: string[]): string {
    const segments: string[] = [];
    for (const segment of parts.join("/").split("/")) {
      if (segment === "..") segments.pop();
      else if (segment !== "" && segment !== ".") segments.push(segment);
    }
    return segments.join("/");
  },
  dirname(p: string): string {
    const slash = p.lastIndexOf("/");
    return slash < 0 ? "" : p.slice(0, slash);
  },
  basename(p: string): string {
    return baseName(p);
  },
  ext(p: string): string {
    const base = baseName(p);
    const dot = dotIndex(base);
    return dot < 0 ? "" : base.slice(dot + 1);
  },
  withExt(p: string, ext: string): string {
    const slash = p.lastIndexOf("/");
    const base = p.slice(slash + 1);
    const dot = dotIndex(base);
    const stem = dot < 0 ? base : base.slice(0, dot);
    const suffix = ext.replace(/^\.+/, "");
    return p.slice(0, slash + 1) + (suffix === "" ? stem : `${stem}.${suffix}`);
  },
  match(pattern: string, p: string): boolean {
    return __rpp.call("glob.match", { pattern, path: p }).value;
  },
};

/** Run a program. Requires `trusted` security with the program in `permissions.process`;
 * only available in the generator and hooks. */
export const process = {
  run(request: ProcessRequest): ProcessResult {
    const reply = __rpp.call(
      "process.run",
      {
        program: request.program,
        args: request.args ?? [],
        cwd: request.cwd,
        env: request.env ?? {},
        timeout_ms: request.timeoutMs,
      },
      request.stdin === undefined ? undefined : toBytes(request.stdin),
    );
    return {
      status: reply.value.status,
      stdout: reply.bytes ?? new Uint8Array(0),
      stderr: reply.value.stderr,
    };
  },
};
