// Stands in for llama-server: node local.mjs -m <file> --port <port>
import { createServer } from "node:http";

const option = (name) => process.argv[process.argv.indexOf(name) + 1];
const props = { model_path: option("-m"), total_slots: 2, default_generation_settings: { n_ctx: 32768 } };
createServer((request, response) => {
  const body = request.url === "/props" ? props : { status: "ok", data: [{ id: "local" }] };
  response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(body));
}).listen(Number(option("--port")), "127.0.0.1", () => console.log("The model is loaded."));
