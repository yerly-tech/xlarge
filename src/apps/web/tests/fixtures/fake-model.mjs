// A model in the building, for the walks (spec 033): an OpenAI-compatible
// endpoint that answers like a model asked for a draft quote would, and
// nothing else. It reads the person's words — "a quote for <customer>: 10 kg
// <product>, 5 kg <product>" — and, turn by turn, finds the customer, finds
// each product, starts the quote and adds its lines, handing back the
// references it was told and never anything else. The server reaches it at the
// address its operator named (`XLARGE_LOCAL_MODELS`), through rig, exactly as
// it would reach Ollama: no part of the product knows this is not a model.
//
// node tests/fixtures/fake-model.mjs <port>

import { createServer } from "node:http";

const port = Number(process.argv[2] ?? "3091");

/** What the person asked for: a customer and the lines. */
function asked(words) {
  const found = /for\s+([^:]+):(.*)$/i.exec(words ?? "");
  if (!found) return null;
  const lines = found[2]
    .split(",")
    .map((line) => line.trim().split(/\s+/))
    .filter((parts) => parts.length >= 2)
    .map((parts) => ({ qty: parts[0], product: parts[parts.length - 1] }));
  return { customer: found[1].trim().split(/\s+/)[0], lines };
}

/** A tool call, the way the Chat Completions API writes one. */
function calling(n, name, args) {
  return {
    role: "assistant",
    content: null,
    tool_calls: [
      { id: `call_${n}`, type: "function", function: { name, arguments: JSON.stringify(args) } },
    ],
  };
}

function answer(body) {
  const messages = body.messages ?? [];
  const person = messages.find((message) => message.role === "user");
  const words = typeof person?.content === "string"
    ? person.content
    : (person?.content ?? []).map((part) => part.text ?? "").join(" ");
  // A draft of one field (spec 095): the product's drafting instructions
  // come first, and the ask is the person's last line.
  const system = messages.find((message) => message.role === "system");
  const preamble = typeof system?.content === "string"
    ? system.content
    : (system?.content ?? []).map((part) => part.text ?? "").join(" ");
  if (preamble.startsWith("You write a first version of one field")) {
    const ask = words.split("\n").filter((line) => line.trim() !== "").pop() ?? "";
    return { role: "assistant", content: `A first version: ${ask}` };
  }
  // A receipt's picture to read (spec 113): what a model would find on one,
  // fenced as models often answer.
  if (preamble.startsWith("You read a photographed shop receipt")) {
    const pictured = (person?.content ?? []).some?.((part) => part.type === "image_url");
    return {
      role: "assistant",
      content: pictured
        ? '```json\n{"day": "2026-10-03", "gross": "240.00", "vatRate": 20}\n```'
        : "There is no picture.",
    };
  }
  // A help question for YerlyBot (spec 036): answered from the first article
  // it was given, named by its id, as the instructions ask.
  if (words.startsWith("Answer in:")) {
    const first = /\n\[([a-z_]+\.[a-z_]+)\] ([^\n]+)/.exec(words);
    return {
      role: "assistant",
      content: first ? `See ${first[2]} [${first[1]}].` : "NOT_COVERED",
    };
  }
  const want = asked(words);
  const told = messages
    .filter((message) => message.role === "tool")
    .map((message) => {
      try {
        return JSON.parse(typeof message.content === "string" ? message.content : message.content?.[0]?.text ?? "{}");
      } catch {
        return {};
      }
    });
  const refused = told.find((one) => one.refused);
  if (!want || refused) {
    return { role: "assistant", content: refused ? `I could not: ${refused.refused}` : "I did not understand." };
  }
  const n = told.length;
  const refs = told.map((one) => one.done);
  const products = want.lines.length;
  if (n === 0) return calling(n, "partners__list", { query: want.customer });
  if (n <= products) return calling(n, "products__list", { query: want.lines[n - 1].product });
  if (n === products + 1) return calling(n, "sales__create_quote", { partner: refs[0] });
  const line = n - products - 2;
  if (line < products) {
    return calling(n, "sales__add_line", {
      id: refs[products + 1],
      product: refs[1 + line],
      qty: want.lines[line].qty,
    });
  }
  return { role: "assistant", content: "The draft quote is ready for you to check." };
}

const server = createServer((request, response) => {
  if (request.method === "GET" && request.url === "/health") {
    response.writeHead(200, { "content-type": "text/plain" });
    response.end("ok");
    return;
  }
  if (request.method !== "POST" || !request.url?.endsWith("/chat/completions")) {
    response.writeHead(404);
    response.end();
    return;
  }
  let raw = "";
  request.on("data", (chunk) => (raw += chunk));
  request.on("end", () => {
    let body = {};
    try {
      body = JSON.parse(raw);
    } catch {
      response.writeHead(400);
      response.end();
      return;
    }
    const message = answer(body);
    response.writeHead(200, { "content-type": "application/json" });
    response.end(
      JSON.stringify({
        id: "chatcmpl-walk",
        object: "chat.completion",
        created: Math.floor(Date.now() / 1000),
        model: body.model ?? "fake",
        choices: [{ index: 0, message, finish_reason: message.tool_calls ? "tool_calls" : "stop" }],
        usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 },
      }),
    );
  });
});
// Node closes a connection nobody has used for five seconds. The server keeps
// its connections to a model, and a question sent as one closed was lost: a
// walk whose steps were some six seconds apart waited for a step that could
// not come.
server.keepAliveTimeout = 0;
server.listen(port, "127.0.0.1");
