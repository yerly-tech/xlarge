import { expect, test } from "@playwright/test";

// The model the walks ask is a process of their own, started by the config.

test("the model in the building does not close a connection between two questions", async ({ request }) => {
  test.skip(!!process.env.XLARGE_WEB_URL, "a server already running has a model of its own");
  const port = process.env.XLARGE_E2E_MODEL_PORT ?? "3091";
  const response = await request.get(`http://127.0.0.1:${port}/health`, {
    headers: { connection: "keep-alive" },
  });
  expect(response.ok()).toBeTruthy();
  // Node says here after how many seconds it will close.
  expect(response.headers()["keep-alive"]).toBeUndefined();
});
