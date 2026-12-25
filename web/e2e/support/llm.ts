// A model provider of the test's own, speaking Ollama's and OpenAI's APIs, that records every
// request the server makes to it.
import { createServer, type IncomingMessage, type Server, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";

export interface Request {
  path: string;
  authorization: string | undefined;
  body: string;
  /** The server closed the connection before the reply was finished. */
  abandoned: boolean;
}

export class FakeLlm {
  readonly requests: Request[] = [];
  /** The reply to the next chats, in the pieces it is streamed in. */
  reply = ["SELECT 1"];
  /** Send the pieces and then keep the reply open until the server gives up. */
  hold = false;
  url = "";
  private constructor(private readonly server: Server) {}

  static async start(): Promise<FakeLlm> {
    const server = createServer();
    const fake = new FakeLlm(server);
    server.on("request", (request, response) => void fake.answer(request, response));
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    fake.url = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    return fake;
  }

  /** The requests that carry a prompt. */
  chats(): Request[] {
    return this.requests.filter((r) => r.path === "/api/chat" || r.path === "/v1/chat/completions");
  }

  private async answer(request: IncomingMessage, response: ServerResponse): Promise<void> {
    let body = "";
    for await (const chunk of request) body += String(chunk);
    const seen: Request = {
      path: request.url ?? "",
      authorization: request.headers.authorization,
      body,
      abandoned: false,
    };
    this.requests.push(seen);
    response.on("close", () => {
      if (!response.writableFinished) seen.abandoned = true;
    });
    const json = (value: unknown) => {
      response.setHeader("content-type", "application/json");
      response.end(JSON.stringify(value));
    };
    if (seen.path === "/api/tags") return json({ models: [{ name: "fake-model" }] });
    if (seen.path === "/v1/models") return json({ data: [{ id: "fake-openai" }] });
    const openai = seen.path === "/v1/chat/completions";
    for (const piece of this.reply) {
      response.write(
        openai
          ? `data: ${JSON.stringify({ choices: [{ delta: { content: piece } }] })}\n\n`
          : `${JSON.stringify({ message: { role: "assistant", content: piece }, done: false })}\n`,
      );
    }
    if (this.hold) return;
    response.end(
      openai
        ? "data: [DONE]\n\n"
        : `${JSON.stringify({ message: { role: "assistant", content: "" }, done: true, prompt_eval_count: 3, eval_count: 2 })}\n`,
    );
  }

  async stop(): Promise<void> {
    this.server.closeAllConnections();
    await new Promise((resolve) => this.server.close(resolve));
  }
}
