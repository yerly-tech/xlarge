// As much of IndexedDB as the till's queue uses, for a test of two tabs over
// one database: each `browserStore()` opens its own connection, a transaction
// that writes has the store to itself until its last request is answered, and
// one that fails leaves nothing behind. A call it does not have is a test that
// fails, not one that passes.

class Request {
  succeed(result) {
    this.result = result;
    this.onsuccess?.();
  }
}

class Transaction {
  #work = [];
  constructor(table) {
    this.table = table;
    table.turn = table.turn.then(() => this.#run());
  }

  objectStore() {
    const ask = (work) => {
      const request = new Request();
      this.#work.push([request, work]);
      return request;
    };
    const { keyPath } = this.table;
    return {
      get: (key) => ask((rows) => structuredClone(rows.get(key))),
      getAll: () => ask((rows) => [...rows.keys()].sort((a, b) => a - b).map((key) => structuredClone(rows.get(key)))),
      put: (value, key) => ask((rows) => void rows.set(keyPath ? value[keyPath] : key, structuredClone(value))),
      add: (value) => ask((rows) => {
        if (rows.has(value[keyPath])) throw new Error("ConstraintError");
        rows.set(value[keyPath], structuredClone(value));
      }),
      delete: (key) => ask((rows) => void rows.delete(key)),
    };
  }

  async #run() {
    const rows = new Map(this.table.rows);
    try {
      while (this.#work.length > 0) {
        const [request, work] = this.#work.shift();
        await null;
        const result = work(rows);
        this.table.written?.();
        request.succeed(result);
      }
    } catch (error) {
      this.error = error;
      this.onabort?.();
      return;
    }
    this.table.rows = rows;
    this.oncomplete?.();
  }
}

/** A database for `globalThis.indexedDB`, with `tables` by database name. */
export function sharedDatabase() {
  const tables = new Map();
  return {
    tables,
    open(name) {
      const request = new Request();
      setTimeout(() => {
        const db = {
          createObjectStore(_, { keyPath } = {}) {
            tables.set(name, { keyPath, rows: new Map(), turn: Promise.resolve() });
          },
          objectStoreNames: { contains: () => tables.has(name) },
          transaction: () => new Transaction(tables.get(name)),
          close() {},
        };
        request.result = db;
        if (!tables.has(name)) request.onupgradeneeded?.();
        request.succeed(db);
      }, 0);
      return request;
    },
  };
}
