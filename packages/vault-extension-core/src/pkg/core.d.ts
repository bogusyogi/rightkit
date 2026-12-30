/* tslint:disable */
/* eslint-disable */

/**
 * The controller. TypeScript registers the browser's listeners and hands each event here.
 */
export class Background {
    free(): void;
    [Symbol.dispose](): void;
    /**
     * Drops expired captures and asks the engine. An operation never relies on this: it asks for itself.
     */
    alarm(name: string): void;
    /**
     * A captured password never follows the person to another origin.
     */
    committed(details: any): void;
    /**
     * The reply to one runtime message: `{ok: true, result}` or `{ok: false, code}`. It never rejects.
     */
    message(message: any, sender: any): Promise<any>;
    constructor(api: any, given: any, inject: Function);
    /**
     * Nor does it outlive its tab.
     */
    removed(tab: number): void;
}

export class DocumentSecretStore {
    free(): void;
    [Symbol.dispose](): void;
    clear(): any;
    drop_tab(tab: number): boolean;
    expired(now: number): any;
    hold(key: any, source: string, username: string, password: string, now: number): boolean;
    navigated(tab: number, document?: string | null, origin?: string | null): boolean;
    constructor();
    restore(key: any, held: any, now: number): boolean;
    size(): number;
    take(key: any, now: number): any;
}

/**
 * `HostClient` for TypeScript: `{connect, protocol, timeoutMs, onLost, signer?}`.
 */
export class Host {
    free(): void;
    [Symbol.dispose](): void;
    call(method: string, params: any, timeout_ms?: number | null): Promise<any>;
    constructor(options: any);
}

export class PendingStore {
    free(): void;
    [Symbol.dispose](): void;
    clear(): any;
    drop_tab(tab: number): boolean;
    expired(now: number): any;
    get(tab: number, now: number, origin: string): any;
    navigated(tab: number, origin?: string | null): boolean;
    constructor();
    set(tab: number, captured: any): void;
    size(): number;
}

export class SignInFlows {
    free(): void;
    [Symbol.dispose](): void;
    advance(key: any, username: string, now: number): boolean;
    begin(key: any, now: number): void;
    clear(): any;
    current(key: any, now: number): any;
    drop_tab(tab: number): boolean;
    finish(key: any): boolean;
    navigated(tab: number, document?: string | null, origin?: string | null): boolean;
    constructor();
    size(): number;
}

/**
 * Signs requests, one at a time, so two never share a counter.
 */
export class Signer {
    free(): void;
    [Symbol.dispose](): void;
    constructor(store?: object | null);
    public_key(): Promise<any>;
    sign(method: string, params: any): Promise<any>;
}

export function address_role_of(field: any): string | undefined;

export function autocomplete_tokens(text: string): any;

/**
 * The limits an app may override.
 */
export function background_defaults(): any;

export function binding_for(form: any, target: any): any;

export function binding_matches_target(binding: any, target: any): boolean;

export function binding_unchanged(before: any, after: any): boolean;

export function capture_params(target: any, captured: any, update: any): any;

export function captured_password(values: any): string | undefined;

export function captured_username(message: any): string;

export function card_role_of(field: any): string | undefined;

export function check_binding(binding: any): string | undefined;

export function check_fill_frame(top: any, target: any, ancestors: any): any;

export function choose_accounts(username: string, offered: any): any;

export function choose_login(page: any, target: any): any;

export function classify_form(fields: any, viewport: any): string;

export function classify_hit(facts: any): string;

/**
 * The constants TypeScript also names, so a test can hold the two together.
 */
export function constants(): any;

export function disable_site(rules: any, host: string): any;

export function enable_site(rules: any, host: string): any;

/**
 * The positions of the fields that are fill targets.
 */
export function fill_target_positions(fields: any, viewport: any): any;

export function fill_transaction(ports: any, tab: any, spec: any): Promise<any>;

export function form_of_kind(page: any, target: any, kinds: any, refusal: string): any;

export function form_unchanged(connected?: boolean | null, seen?: string | null, described?: string | null, expected?: string | null): boolean;

export function frame_changed(before: any, after: any): string | undefined;

/**
 * `{ok, positions}` over the input's fields, or `{ok: false, reason}`.
 */
export function guard_form(input: any): any;

export function host_class(host: string): string;

/**
 * A submitted form as the page sent it, judged: `{username, password}`, or null when it is not a capture.
 */
export function judge_capture(message: any): any;

export function judge_write_refusal(reply: any, message: any): string | undefined;

export function lock_banner(state: any): string;

export function lock_guard(state: any, now: number): any;

export function lock_must_purge(state: any): boolean;

export function lock_next(state: any, event: any): any;

export function lock_parse_reply(raw: any): any;

export function lock_unchanged(before: any, after: any): boolean;

export function mixed_roots(targets: any): boolean;

export function opt_in_origin(rules: any, url: string): any;

export function origin_of(url: string): string;

export function page_expectations(raw: any, form_id: string, keys: any, origin?: string | null): any;

export function page_params(target: any): any;

export function parse_page_report(raw: any): any;

export function parse_related_table(text: string): any;

export function place_refusal(place: any, expected_origin: string): string | undefined;

export function plain_text(text: string, max: number): boolean;

export function plan_address(input: any, selection: any, labels: any): any;

export function plan_card(input: any, selection: any, labels: any): any;

/**
 * `plan(input)` is the caller's card or address plan; the verdict it gave for the accepted form is returned as it is.
 */
export function plan_on_page(before: any, after: any, target: any, plan: Function): any;

export function policy_for(field: any): any;

/**
 * A background reply: its result, or an error whose message is the refusal code.
 */
export function popup_reply(reply: any): any;

export function profile_choices_of(found: any, max: number): any;

export function propose_origin(url: string): any;

export function propose_update(username: string, offered: any): any;

export function related_origins(table: any, origin: string): any;

export function require_open_with(ports: any): Promise<any>;

export function same_facts(seen: any, expected: any): boolean;

/**
 * The loader's `(code) => new Refusal(code)` and `(error) => error instanceof Refusal ? error.code : undefined`.
 */
export function set_errors(make: Function, code_of: Function): void;

/**
 * What the key is generated with, for the build's policy check.
 */
export function signing_key_policy(): any;

export function site_verdict(rules: any, url: string): any;

export function start_popup(api: any, options: any): Promise<any>;

export function submit_target_of(action: string, buttons: any): string;

export function summaries_of(found: any, max: number): any;

export function tab_agrees_with_top(tab: any, top: any): boolean;

export function until_approved_with(ports: any, tab: any, before: any, ask: Function, wait_ms?: number | null, poll_ms?: number | null): Promise<any>;

export function username_key_for(fields: any, password_key: string, viewport: any): string | undefined;

export function username_key_on_page(page: any, form_id: string, password_key: string): string | undefined;

export function valid_capture_fields(username: any, password: any): boolean;

export function valid_item_id(id: any, max: number): boolean;

export function visible_to_person(facts: any): boolean;

export function withdraw_opt_in(rules: any, origin: string): any;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
