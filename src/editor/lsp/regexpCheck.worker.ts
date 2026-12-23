import { evaluateRegExp, type RegExpCheck, type RegExpWorkerMessage } from "./regexpCheck";

const post = (message: RegExpWorkerMessage) => self.postMessage(message);

self.onmessage = (event: MessageEvent<RegExpCheck>) => {
  post("started");
  try {
    post(evaluateRegExp(event.data));
  } catch {
    // The engine gave up on the match (its own stack or backtracking limit).
    post("failed");
  }
};
