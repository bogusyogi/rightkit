/**
 * Browser stand-in for Node's `stream`. jszip's browser build (`dist/jszip.min.js`) resolves `stream` through its
 * browserify map, so a Vite bundle needs a module for it. This is the emitter part only: jszip then sees no
 * `Readable` and keeps its non-stream code paths. Wired by `nodeStreamAlias()` from `@rightkit/config/vite`.
 */
type Listener = (...args: unknown[]) => void;

interface StreamLike {
  __listeners?: Record<string, Listener[]>;
}

function listenersFor(stream: StreamLike, eventName: string): Listener[] {
  stream.__listeners ??= Object.create(null) as Record<string, Listener[]>;
  stream.__listeners[eventName] ??= [];
  return stream.__listeners[eventName];
}

export function Stream(this: StreamLike) {
  this.__listeners = Object.create(null) as Record<string, Listener[]>;
}

Stream.prototype.on = function on(this: StreamLike, eventName: string, listener: Listener) {
  listenersFor(this, eventName).push(listener);
  return this;
};

Stream.prototype.emit = function emit(this: StreamLike, eventName: string, ...args: unknown[]) {
  const listeners = this.__listeners?.[eventName] ?? [];
  for (const listener of listeners) listener(...args);
  return listeners.length > 0;
};

Stream.prototype.removeAllListeners = function removeAllListeners(
  this: StreamLike,
  eventName?: string,
) {
  if (!this.__listeners) return this;
  if (eventName) {
    delete this.__listeners[eventName];
  } else {
    this.__listeners = Object.create(null) as Record<string, Listener[]>;
  }
  return this;
};
