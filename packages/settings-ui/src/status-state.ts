// Reducers for async settings panels: request checks, auth statuses and sync status.

export interface RequestState<T> {
  status: T | null;
  loading: boolean;
  err: string | null;
}

export type RequestAction<T> =
  | { type: "start" }
  | { type: "succeed"; status: T }
  | { type: "fail"; message: string }
  | { type: "finish" };

export function initialRequestState<T>(): RequestState<T> {
  return { status: null, loading: false, err: null };
}

/** Start clears the error and sets loading; finish clears loading. */
export function requestReducer<T>(state: RequestState<T>, action: RequestAction<T>): RequestState<T> {
  switch (action.type) {
    case "start":
      return { ...state, loading: true, err: null };
    case "succeed":
      return { ...state, status: action.status };
    case "fail":
      return { ...state, err: action.message };
    case "finish":
      return { ...state, loading: false };
  }
}

export interface AuthState<A> {
  statuses: A[];
  err: string | null;
}

export type AuthAction<A> =
  | { type: "clearErr" }
  | { type: "loaded"; statuses: A[] }
  | { type: "fail"; message: string };

export function initialAuthState<A>(): AuthState<A> {
  return { statuses: [], err: null };
}

export function authReducer<A>(state: AuthState<A>, action: AuthAction<A>): AuthState<A> {
  switch (action.type) {
    case "clearErr":
      return { ...state, err: null };
    case "loaded":
      return { statuses: action.statuses, err: null };
    case "fail":
      return { ...state, err: action.message };
  }
}

export interface SyncState<S> {
  status: S | null;
  err: string | null;
}

export type SyncAction<S> =
  | { type: "clearErr" }
  | { type: "status"; status: S; clearErr?: boolean }
  | { type: "fail"; message: string };

export function initialSyncState<S>(): SyncState<S> {
  return { status: null, err: null };
}

export function syncReducer<S>(state: SyncState<S>, action: SyncAction<S>): SyncState<S> {
  switch (action.type) {
    case "clearErr":
      return { ...state, err: null };
    case "status":
      return action.clearErr
        ? { ...state, status: action.status, err: null }
        : { ...state, status: action.status };
    case "fail":
      return { ...state, err: action.message };
  }
}
