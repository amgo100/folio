// Calls over a MessagePort: the client's end sends `{ id, target, method,
// args }`, the core's end answers `{ id, ok: true, value }` or `{ id, ok:
// false, error }`. An answer that is a `Remote` is kept by the core's end
// and sent as a handle, `{ handle }`, which later calls name as their
// target; target 0 is the object the core's end serves. Byte arrays in
// arguments and answers are transferred, not copied.

/** A call from the client. */
export interface Call { id: number; target: number; method: string; args: unknown[] }
/** An answer from the core. */
export type Answer =
  | { id: number; ok: true; value: unknown }
  | { id: number; ok: false; error: { name: string; message: string } };
/** An object kept by the core's end, named by its handle. */
export interface Handle { handle: number }

/** Marks an answer to keep on the core's end and send as a handle. */
export class Remote<T extends object = object> {
  constructor(readonly object: T) {}
}

/** A call the core answered with an error. */
export class CoreError extends Error {
  constructor(message: string, readonly kind: string) {
    super(message);
    this.name = "CoreError";
  }
}

/** The byte buffers in a value, to transfer them. */
function transferables(value: unknown, out: ArrayBuffer[] = [], depth = 0): ArrayBuffer[] {
  if (depth > 4 || value === null || typeof value !== "object") return out;
  if (ArrayBuffer.isView(value)) {
    const buffer = value.buffer;
    // A view of part of a buffer, or of a shared one, is copied.
    if (buffer instanceof ArrayBuffer && value.byteOffset === 0 && value.byteLength === buffer.byteLength
      && !out.includes(buffer)) out.push(buffer);
    return out;
  }
  for (const v of Array.isArray(value) ? value : Object.values(value)) transferables(v, out, depth + 1);
  return out;
}

/**
 * Serves `root`'s methods over `port`: each call runs the method of the
 * target its handle names, awaited, and answers with its value. Returns a
 * function that stops serving.
 */
export function serve(port: MessagePort, root: object): () => void {
  const objects = new Map<number, object>([[0, root]]);
  let next = 1;
  port.onmessage = async (event: MessageEvent<Call | { release: number }>) => {
    const message = event.data;
    if ("release" in message) {
      if (message.release !== 0) objects.delete(message.release);
      return;
    }
    const { id, target, method, args } = message;
    let answer: Answer;
    try {
      const object = objects.get(target) as Record<string, unknown> | undefined;
      if (!object) throw new Error(`no object ${target}`);
      const member = object[method];
      if (typeof member !== "function" || method.startsWith("_") || method === "constructor") {
        throw new Error(`no method ${method}`);
      }
      let value: unknown = await (member as (...a: unknown[]) => unknown).apply(object, args);
      if (value instanceof Remote) {
        const handle = next++;
        objects.set(handle, value.object);
        value = { handle } satisfies Handle;
      }
      answer = { id, ok: true, value };
    } catch (e) {
      const error = e instanceof Error ? e : new Error(String(e));
      answer = { id, ok: false, error: { name: error.name, message: error.message } };
    }
    port.postMessage(answer, answer.ok ? transferables(answer.value) : []);
  };
  return () => {
    port.onmessage = null;
    objects.clear();
  };
}

/** The client's end of a port. */
export class Connection {
  private next = 1;
  private waiting = new Map<number, { resolve: (v: unknown) => void; reject: (e: Error) => void }>();

  constructor(private readonly port: MessagePort) {
    port.onmessage = (event: MessageEvent<Answer>) => {
      const answer = event.data;
      const waiter = this.waiting.get(answer.id);
      if (!waiter) return;
      this.waiting.delete(answer.id);
      if (answer.ok) waiter.resolve(answer.value);
      else waiter.reject(new CoreError(answer.error.message, answer.error.name));
    };
  }

  /** Calls `method` of the object `target` names on the core's end. */
  call<T>(target: number, method: string, args: unknown[] = []): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      const id = this.next++;
      this.waiting.set(id, { resolve: resolve as (v: unknown) => void, reject });
      const call: Call = { id, target, method, args };
      this.port.postMessage(call, transferables(args));
    });
  }

  /** Lets the core's end drop the object a handle names. */
  release(handle: number): void {
    this.port.postMessage({ release: handle });
  }

  /** Stops listening; calls still waiting fail. */
  close(): void {
    this.port.onmessage = null;
    for (const waiter of this.waiting.values()) waiter.reject(new CoreError("the connection is closed", "Closed"));
    this.waiting.clear();
    this.port.close();
  }
}
