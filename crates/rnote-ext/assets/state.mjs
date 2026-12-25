// `state`: an object that tells who shows it when a field changes.

import { Effect, SubscriptionRef } from "effect";

const REF = Symbol("ref");

/** Freezes `value` and its lists, so a change must make a new one. */
export const seal = (value) => {
  for (const v of Object.values(value)) if (Array.isArray(v)) Object.freeze(v);
  return Object.freeze(value);
};

/** An object whose fields draw again when they change. */
export function state(init, options) {
  if (options?.save !== undefined) throw new Error("save works only in the state of a config");
  if (init === null || typeof init !== "object" || Array.isArray(init)) {
    throw new TypeError("state needs an object, such as state({ picked: null })");
  }
  const ref = Effect.runSync(SubscriptionRef.make(seal({ ...init })));
  const now = () => SubscriptionRef.getUnsafe(ref);
  return new Proxy(Object.create(null), {
    get: (_, key) => (key === REF ? ref : now()[key]),
    has: (_, key) => key === REF || key in now(),
    ownKeys: () => Reflect.ownKeys(now()),
    getOwnPropertyDescriptor: (_, key) => {
      const value = now();
      if (!(key in value)) return undefined;
      return { value: value[key], enumerable: true, configurable: true, writable: true };
    },
    set: (_, key, value) => {
      const old = now();
      if (!(key in old)) {
        throw new TypeError(
          `state has no field "${String(key)}". It has ${Object.keys(old).join(", ")}`,
        );
      }
      if (!Object.is(old[key], value)) {
        Effect.runSync(SubscriptionRef.set(ref, seal({ ...old, [key]: value })));
      }
      return true;
    },
    deleteProperty: () => {
      throw new TypeError("a field of state cannot be deleted");
    },
  });
}

state.ref = (s) => {
  const ref = refOf(s);
  if (!ref) throw new TypeError("state.ref needs what state() gave");
  return ref;
};

/** The ref behind what `state` gave, else null. */
export const refOf = (v) => (v !== null && typeof v === "object" ? (v[REF] ?? null) : null);
