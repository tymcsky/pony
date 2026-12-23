// A stand-in for the Anthropic API that answers with a fixed list of replies.
import { createServer } from "node:http";

export const say = (text) => [{ type: "text", text }];
export const call = (name, input) => [{ type: "tool_use", id: `toolu_${Math.random().toString(36).slice(2)}`, name, input }];

/** An answer that never ends. */
export const hang = () => null;

/** `suggestions` are the answers when Pony asks what could come next, after each turn. */
export async function startModel(replies, suggestions = []) {
  const requests = [];
  const server = createServer(async (request, response) => {
    let body = "";
    for await (const chunk of request) body += chunk;
    if (request.method !== "POST") return response.writeHead(404).end();
    const asked = JSON.parse(body);
    // When that is asked depends on the time, so it is not one of the requests.
    const suggests = JSON.stringify(asked.messages.at(-1)).includes("NEXT: <message>");
    // Pony compares the result with the request before a longer turn ends. Everything is fine here.
    const checks = JSON.stringify(asked.system ?? "").includes("You check the work of a coding agent");
    if (!suggests && !checks) requests.push(asked);
    const reply = suggests ? say(suggestions.shift() ?? "NEXT: none") : checks ? say("OK: The sums | The file changed.") : replies.shift();
    const content = reply ?? (reply === null ? [] : say("There is nothing left to say."));
    response.writeHead(200, { "content-type": "text/event-stream" });
    const send = (event) => response.write(`event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`);
    const usage = { input_tokens: 1000, output_tokens: 1 };
    const message = { id: "msg_1", type: "message", role: "assistant", model: asked.model, content: [], stop_reason: null, stop_sequence: null, usage };
    send({ type: "message_start", message });
    if (reply === null) return;
    for (const [index, block] of content.entries()) {
      const isText = block.type === "text";
      send({ type: "content_block_start", index, content_block: isText ? { type: "text", text: "" } : { ...block, input: {} } });
      const pieces = isText ? block.text.split(/(?<= )/) : [JSON.stringify(block.input)];
      for (const piece of pieces) {
        send({ type: "content_block_delta", index, delta: isText ? { type: "text_delta", text: piece } : { type: "input_json_delta", partial_json: piece } });
        await new Promise((resolve) => setTimeout(resolve, 10));
      }
      send({ type: "content_block_stop", index });
    }
    const stop = content.some((block) => block.type === "tool_use") ? "tool_use" : "end_turn";
    send({ type: "message_delta", delta: { stop_reason: stop, stop_sequence: null }, usage: { output_tokens: 100 } });
    send({ type: "message_stop" });
    response.end();
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { url: `http://127.0.0.1:${server.address().port}`, requests, close: () => { server.close(); server.closeAllConnections(); } };
}
