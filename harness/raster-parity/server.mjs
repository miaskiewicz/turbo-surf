import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { resolve, extname } from "node:path";
import { fileURLToPath } from "node:url";

export const fixtures = resolve(fileURLToPath(new URL("./fixtures/", import.meta.url)));
const types = {
  ".html": "text/html",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".js": "text/javascript",
  ".wasm": "application/wasm",
};

export async function startServer() {
  const vendor = resolve(
    process.env.DOTLOTTIE_DIST ?? "../website-global/node_modules/@lottiefiles/dotlottie-web/dist",
  );
  const server = createServer(async (request, response) => {
    const path = new URL(request.url, "http://localhost").pathname;
    const root = path.startsWith("/vendor/") ? vendor : fixtures;
    const file = resolve(root, `.${path.replace(/^\/vendor/, "")}`);
    if (!file.startsWith(`${root}/`)) {
      response.writeHead(403).end();
      return;
    }
    try {
      const body = await readFile(file);
      response.writeHead(200, {
        "content-type": types[extname(file)] ?? "application/octet-stream",
      });
      response.end(body);
    } catch {
      response.writeHead(404).end();
    }
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  return {
    origin: `http://127.0.0.1:${server.address().port}`,
    close: () => new Promise((done) => server.close(done)),
  };
}
