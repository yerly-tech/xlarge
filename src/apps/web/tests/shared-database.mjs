// As much of IndexedDB as the till's queue uses, for a test of several tabs
// over one browser: a transaction has its database to itself until its last
// request is answered, and one that fails leaves nothing behind. A call it does
// not have is a test that fails, not one that passes.

class Request {
  succeed(result) {
    this.result = result;
    this.onsuccess?.();
  }
}

class Transaction {
  #work = [];
  #before;
  constructor(database, mode) {
    this.database = database;
    this.mode = mode;
    database.turn = database.turn.then(() => this.#run());
  }

  objectStore(name) {
    const { keyPath } = this.database.stores.get(name);
    const ask = (writes, work) => {
      if (writes && this.mode !== "readwrite") throw new Error("ReadOnlyError");
      const request = new Request();
      this.#work.push([request, () => work(this.database.stores.get(name).rows)]);
      return request;
    };
    const keep = (rows, value, key) => void rows.set(keyPath ? value[keyPath] : key, structuredClone(value));
    return {
      get: (key) => ask(false, (rows) => structuredClone(rows.get(key))),
      getAll: () => ask(false, (rows) => [...rows].sort(([a], [b]) => a - b).map(([, row]) => structuredClone(row))),
      put: (value, key) => ask(true, (rows) => keep(rows, value, key)),
      add: (value, key) => ask(true, (rows) => {
        if (rows.has(keyPath ? value[keyPath] : key)) throw new Error("ConstraintError");
        keep(rows, value, key);
      }),
      delete: (key) => ask(true, (rows) => void rows.delete(key)),
    };
  }

  async #run() {
    const { stores } = this.database;
    this.#before = new Map([...stores].map(([name, { rows }]) => [name, new Map(rows)]));
    try {
      while (this.#work.length > 0) {
        const [request, work] = this.#work.shift();
        await null;
        const result = work();
        this.database.answered?.();
        request.succeed(result);
      }
    } catch (error) {
      for (const [name, rows] of this.#before) stores.get(name).rows = rows;
      this.error = error;
      this.onerror?.();
      this.onabort?.();
      return;
    }
    this.oncomplete?.();
  }
}

/** A browser's databases for `globalThis.indexedDB`, by name. `opening`, when a
 *  test sets it, is waited for before a database opens, and refuses it by
 *  throwing. */
export function sharedDatabase() {
  const databases = new Map();
  const factory = {
    databases,
    opening: undefined,
    open(name) {
      const request = new Request();
      const open = async () => {
        await new Promise((resolve) => setTimeout(resolve, 0));
        await factory.opening?.(name);
        if (!databases.has(name)) {
          const made = { stores: new Map(), turn: Promise.resolve() };
          let aborted = false;
          request.transaction = { abort: () => { aborted = true; } };
          request.result = {
            createObjectStore: (store, { keyPath } = {}) => made.stores.set(store, { keyPath, rows: new Map() }),
            objectStoreNames: { contains: (store) => made.stores.has(store) },
          };
          request.onupgradeneeded?.();
          request.transaction = null;
          if (aborted) throw new Error("AbortError");
          databases.set(name, made);
        }
        const database = databases.get(name);
        request.succeed({ transaction: (_, mode = "readonly") => new Transaction(database, mode), close() {} });
      };
      open().catch((error) => {
        request.error = error;
        request.onerror?.();
      });
      return request;
    },
  };
  return factory;
}
