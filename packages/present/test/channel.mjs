// Message channels that count the messages in flight, so that a test
// waits until every window and the controller have handled what was
// sent, however slowly the machine runs, instead of for a fixed time
// that a loaded machine overruns. The controller answers each command
// at once, so no message in flight means nothing more will happen.

import { MessageChannel as NodeChannel } from "node:worker_threads";

let inFlight = 0;

/** A `MessageChannel` whose messages `settle` waits for. */
export class MessageChannel extends NodeChannel {
  constructor() {
    super();
    for (const [from, to] of [[this.port1, this.port2], [this.port2, this.port1]]) {
      const post = from.postMessage.bind(from);
      from.postMessage = (...args) => {
        inFlight++;
        post(...args);
      };
      // Added after the code under test listens, as it does when it is
      // given the port; a message is counted off once every listener ran.
      // Unreferenced, as a port the code never uses must not keep the
      // test's process alive; `settle`'s timers do while it waits.
      queueMicrotask(() => {
        to.on("message", () => inFlight--);
        to.unref();
      });
    }
  }
}

/**
 * Waits until every message sent has been handled (at most `ms`; a closed
 * port drops what was in flight), and at least one turn of the event loop.
 */
export async function settle(ms = 10_000) {
  const end = Date.now() + ms;
  do await new Promise((r) => setTimeout(r, 1));
  while (inFlight > 0 && Date.now() < end);
}
